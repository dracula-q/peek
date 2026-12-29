//! Read-only ZIP reader for DOCX/XLSX/ODS. Supports store and deflate. Zip-slip names are rejected.

use super::inflate::inflate_raw;
use super::limits::{MAX_ARCHIVE_TOTAL_BYTES, MAX_STREAM_BYTES, MAX_ZIP_ENTRIES};

#[derive(Debug, Clone)]
pub struct ZipEntry {
    pub name: String,
    pub method: u16,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    pub flags: u16,
}

#[derive(Debug, Clone)]
pub struct ZipArchive<'a> {
    data: &'a [u8],
    pub entries: Vec<ZipEntry>,
}

fn u16_le(data: &[u8], off: usize) -> Result<u16, String> {
    data.get(off..off + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| "truncated ZIP field".into())
}

fn u32_le(data: &[u8], off: usize) -> Result<u32, String> {
    data.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| "truncated ZIP field".into())
}

fn u64_le(data: &[u8], off: usize) -> Result<u64, String> {
    data.get(off..off + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| "truncated ZIP field".into())
}

/// Normalize a ZIP member name and reject zip-slip / absolute paths.
pub fn sanitize_zip_name(name: &str) -> Result<String, String> {
    let replaced = name.replace('\\', "/");
    if replaced.starts_with('/') || replaced.starts_with("//") {
        return Err(format!("ZIP entry escapes archive root: {name}"));
    }
    if replaced.len() >= 2 && replaced.as_bytes()[1] == b':' {
        return Err(format!("ZIP entry escapes archive root: {name}"));
    }
    let mut parts = Vec::new();
    for part in replaced.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(format!("ZIP entry escapes archive root: {name}"));
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(format!("empty ZIP entry name: {name}"));
    }
    Ok(parts.join("/"))
}

fn find_eocd(data: &[u8]) -> Result<usize, String> {
    if data.len() < 22 {
        return Err("not a ZIP archive".into());
    }
    let max_back = data.len().min(22 + 65535);
    let start = data.len() - max_back;
    for i in (start..=data.len() - 22).rev() {
        if data[i..].starts_with(&[0x50, 0x4B, 0x05, 0x06]) {
            let comment_len = u16_le(data, i + 20)? as usize;
            if i + 22 + comment_len == data.len() {
                return Ok(i);
            }
        }
    }
    Err("ZIP end-of-central-directory not found".into())
}

fn zip64_extra_sizes(
    extra: &[u8],
    uncompressed_32: u32,
    compressed_32: u32,
    offset_32: u32,
) -> Result<(u64, u64, u64), String> {
    let mut uncompressed = u64::from(uncompressed_32);
    let mut compressed = u64::from(compressed_32);
    let mut offset = u64::from(offset_32);
    let mut i = 0usize;
    while i + 4 <= extra.len() {
        let id = u16::from_le_bytes([extra[i], extra[i + 1]]);
        let size = u16::from_le_bytes([extra[i + 2], extra[i + 3]]) as usize;
        i += 4;
        if i + size > extra.len() {
            break;
        }
        if id == 0x0001 {
            let mut p = i;
            if uncompressed_32 == 0xFFFF_FFFF {
                uncompressed = u64_le(extra, p)?;
                p += 8;
            }
            if compressed_32 == 0xFFFF_FFFF {
                compressed = u64_le(extra, p)?;
                p += 8;
            }
            if offset_32 == 0xFFFF_FFFF {
                offset = u64_le(extra, p)?;
            }
            break;
        }
        i += size;
    }
    Ok((uncompressed, compressed, offset))
}

impl<'a> ZipArchive<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 4 || !data.starts_with(&[0x50, 0x4B]) {
            return Err("not a ZIP archive".into());
        }
        let eocd = find_eocd(data)?;
        let mut total_entries = u16_le(data, eocd + 10)? as u64;
        let mut cd_size = u64::from(u32_le(data, eocd + 12)?);
        let mut cd_offset = u64::from(u32_le(data, eocd + 16)?);

        if cd_offset == 0xFFFF_FFFF || total_entries == 0xFFFF || cd_size == 0xFFFF_FFFF {
            if eocd >= 20 && data[eocd - 20..].starts_with(&[0x50, 0x4B, 0x06, 0x07]) {
                let zip64_eocd = u64_le(data, eocd - 12)? as usize;
                if zip64_eocd + 56 <= data.len()
                    && data[zip64_eocd..].starts_with(&[0x50, 0x4B, 0x06, 0x06])
                {
                    total_entries = u64_le(data, zip64_eocd + 32)?;
                    cd_size = u64_le(data, zip64_eocd + 40)?;
                    cd_offset = u64_le(data, zip64_eocd + 48)?;
                }
            }
        }

        if total_entries as usize > MAX_ZIP_ENTRIES {
            return Err(format!(
                "ZIP has too many entries ({total_entries} > {MAX_ZIP_ENTRIES})"
            ));
        }
        let cd_offset = cd_offset as usize;
        let cd_end = cd_offset.saturating_add(cd_size as usize);
        if cd_end > data.len() {
            return Err("ZIP central directory is truncated".into());
        }

        let mut entries = Vec::new();
        let mut pos = cd_offset;
        for _ in 0..total_entries {
            if pos + 46 > data.len() || !data[pos..].starts_with(&[0x50, 0x4B, 0x01, 0x02]) {
                return Err("invalid ZIP central directory header".into());
            }
            let flags = u16_le(data, pos + 8)?;
            let method = u16_le(data, pos + 10)?;
            let compressed_32 = u32_le(data, pos + 20)?;
            let uncompressed_32 = u32_le(data, pos + 24)?;
            let name_len = u16_le(data, pos + 28)? as usize;
            let extra_len = u16_le(data, pos + 30)? as usize;
            let comment_len = u16_le(data, pos + 32)? as usize;
            let offset_32 = u32_le(data, pos + 42)?;
            let name_start = pos + 46;
            let extra_start = name_start + name_len;
            let next = extra_start + extra_len + comment_len;
            if next > data.len() {
                return Err("truncated ZIP central directory entry".into());
            }
            let raw_name = std::str::from_utf8(&data[name_start..name_start + name_len])
                .unwrap_or("")
                .to_string();
            if raw_name.ends_with('/') {
                pos = next;
                continue;
            }
            let name = sanitize_zip_name(&raw_name)?;
            let extra = &data[extra_start..extra_start + extra_len];
            let (uncompressed_size, compressed_size, local_header_offset) =
                zip64_extra_sizes(extra, uncompressed_32, compressed_32, offset_32)?;
            if uncompressed_size as usize > MAX_STREAM_BYTES {
                return Err(format!(
                    "ZIP entry {name} exceeds decompressed limit of {MAX_STREAM_BYTES} bytes"
                ));
            }
            entries.push(ZipEntry {
                name,
                method,
                compressed_size,
                uncompressed_size,
                local_header_offset,
                flags,
            });
            pos = next;
        }
        Ok(Self { data, entries })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.name.as_str())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.iter().any(|e| e.name == name)
    }

    pub fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.name == name)
            .ok_or_else(|| format!("ZIP entry not found: {name}"))?;
        self.read_entry(entry)
    }

    pub fn read_entry(&self, entry: &ZipEntry) -> Result<Vec<u8>, String> {
        if entry.flags & 0x1 != 0 {
            return Err(format!(
                "encrypted ZIP entry is not supported: {}",
                entry.name
            ));
        }
        let off = entry.local_header_offset as usize;
        if off + 30 > self.data.len() || !self.data[off..].starts_with(&[0x50, 0x4B, 0x03, 0x04]) {
            return Err(format!("invalid local header for {}", entry.name));
        }
        let name_len = u16_le(self.data, off + 26)? as usize;
        let extra_len = u16_le(self.data, off + 28)? as usize;
        let data_start = off + 30 + name_len + extra_len;
        let comp_size = entry.compressed_size as usize;
        let data_end = data_start.saturating_add(comp_size);
        if data_end > self.data.len() {
            return Err(format!("truncated ZIP data for {}", entry.name));
        }
        let payload = &self.data[data_start..data_end];
        match entry.method {
            0 => {
                if payload.len() > MAX_STREAM_BYTES {
                    return Err(format!(
                        "ZIP entry {} exceeds decompressed limit of {MAX_STREAM_BYTES} bytes",
                        entry.name
                    ));
                }
                Ok(payload.to_vec())
            }
            8 => inflate_raw(payload, MAX_STREAM_BYTES),
            other => Err(format!(
                "unsupported ZIP compression method {other} for {}",
                entry.name
            )),
        }
    }

    pub fn read_optional(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        if self.contains(name) {
            self.read(name).map(Some)
        } else {
            Ok(None)
        }
    }
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Build an uncompressed ZIP archive (fixtures and tests).
pub fn build_store_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut centrals = Vec::new();
    for &(name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let name_bytes = name.as_bytes();
        out.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        let mut cd = Vec::new();
        cd.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
        centrals.push(cd);
    }
    let cd_offset = out.len() as u32;
    let mut cd_size = 0u32;
    for cd in &centrals {
        cd_size += cd.len() as u32;
        out.extend_from_slice(cd);
    }
    out.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Build a ZIP with one deflated entry (tests).
pub fn build_deflate_zip(name: &str, data: &[u8]) -> Vec<u8> {
    let packed = super::inflate::deflate_stored(data);
    let mut out = Vec::new();
    let crc = crc32(data);
    let name_bytes = name.as_bytes();
    out.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(&packed);

    let cd_offset = out.len() as u32;
    out.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(name_bytes);
    let cd_size = (out.len() as u32) - cd_offset;
    out.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn check_total_budget(used: usize, add: usize) -> Result<usize, String> {
    let next = used.saturating_add(add);
    if next > MAX_ARCHIVE_TOTAL_BYTES {
        Err(format!(
            "archive decompressed size exceeds limit of {MAX_ARCHIVE_TOTAL_BYTES} bytes"
        ))
    } else {
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_roundtrip() {
        let zip = build_store_zip(&[("word/document.xml", b"<w:t>Hi</w:t>")]);
        let archive = ZipArchive::parse(&zip).unwrap();
        assert!(archive.contains("word/document.xml"));
        assert_eq!(archive.read("word/document.xml").unwrap(), b"<w:t>Hi</w:t>");
    }

    #[test]
    fn deflate_roundtrip() {
        let zip = build_deflate_zip("content.xml", b"spreadsheet");
        let archive = ZipArchive::parse(&zip).unwrap();
        assert_eq!(archive.read("content.xml").unwrap(), b"spreadsheet");
    }

    #[test]
    fn rejects_zip_slip() {
        assert!(sanitize_zip_name("../etc/passwd").is_err());
        assert!(sanitize_zip_name("/abs").is_err());
        assert!(sanitize_zip_name("word/../../x").is_err());
        assert_eq!(
            sanitize_zip_name("word/./document.xml").unwrap(),
            "word/document.xml"
        );
    }
}
