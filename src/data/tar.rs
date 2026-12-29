//! TAR / TAR.GZ listing and single-member extraction with scan limits.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::inflate::gunzip;
use super::limits::{MAX_ARCHIVE_ENTRIES, MAX_EXTRACT_BYTES, MAX_TAR_SCAN_BYTES};
use super::pathutil::normalize_inner;

#[derive(Debug, Clone)]
pub struct TarEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub typeflag: u8,
}

fn parse_octal(field: &[u8]) -> u64 {
    let s = field
        .iter()
        .copied()
        .filter(|&b| b != 0 && b != b' ')
        .collect::<Vec<_>>();
    if s.is_empty() {
        return 0;
    }
    // GNU base-256
    if field.first().copied().unwrap_or(0) & 0x80 != 0 {
        let mut v = 0u64;
        for (i, &b) in field.iter().enumerate() {
            let val = if i == 0 { b & 0x7F } else { b };
            v = (v << 8) | u64::from(val);
        }
        return v;
    }
    let txt = String::from_utf8_lossy(&s);
    u64::from_str_radix(txt.trim(), 8).unwrap_or(0)
}

fn header_name(block: &[u8; 512]) -> String {
    let name = cstr(&block[0..100]);
    let prefix = cstr(&block[345..500]);
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

fn cstr(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn is_zero_block(block: &[u8; 512]) -> bool {
    block.iter().all(|&b| b == 0)
}

fn load_tar_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(|e| format!("open TAR: {e}"))?;
    let len = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("TAR size: {e}"))?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| format!("TAR seek: {e}"))?;
    let mut magic = [0u8; 2];
    let n = file.read(&mut magic).unwrap_or(0);
    file.seek(SeekFrom::Start(0))
        .map_err(|e| format!("TAR seek: {e}"))?;
    if n == 2 && magic == [0x1F, 0x8B] {
        if len as usize > MAX_TAR_SCAN_BYTES {
            return Err(format!(
                "compressed TAR larger than {MAX_TAR_SCAN_BYTES} byte scan limit"
            ));
        }
        let mut gz = Vec::new();
        file.take(MAX_TAR_SCAN_BYTES as u64 + 1)
            .read_to_end(&mut gz)
            .map_err(|e| format!("read TAR.GZ: {e}"))?;
        return gunzip(&gz, MAX_TAR_SCAN_BYTES);
    }
    if len as usize > MAX_TAR_SCAN_BYTES {
        // Uncompressed TAR can be scanned by seeking; load only if within limit for simplicity
        // of the in-memory parser. Larger files still work if they fit the scan cap.
        return Err(format!(
            "TAR larger than {MAX_TAR_SCAN_BYTES} byte scan limit"
        ));
    }
    let mut buf = Vec::new();
    file.take(MAX_TAR_SCAN_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read TAR: {e}"))?;
    if buf.len() > MAX_TAR_SCAN_BYTES {
        return Err("TAR exceeds scan limit".into());
    }
    Ok(buf)
}

struct TarIter<'a> {
    data: &'a [u8],
    pos: usize,
    long_name: Option<String>,
    pax_path: Option<String>,
}

impl<'a> TarIter<'a> {
    fn next_entry(&mut self) -> Result<Option<(TarEntry, usize)>, String> {
        loop {
            if self.pos + 512 > self.data.len() {
                return Ok(None);
            }
            let mut block = [0u8; 512];
            block.copy_from_slice(&self.data[self.pos..self.pos + 512]);
            self.pos += 512;
            if is_zero_block(&block) {
                return Ok(None);
            }
            let size = parse_octal(&block[124..136]);
            let typeflag = block[156];
            let data_pos = self.pos;
            let padded = size.div_ceil(512) * 512;
            if data_pos as u64 + padded > self.data.len() as u64 {
                return Err("truncated TAR member".into());
            }
            self.pos = data_pos + padded as usize;

            if typeflag == b'L' {
                let n = size as usize;
                let raw = &self.data[data_pos..data_pos + n.min(self.data.len() - data_pos)];
                self.long_name = Some(cstr(raw));
                continue;
            }
            if typeflag == b'K' {
                continue;
            }
            if typeflag == b'x' || typeflag == b'g' {
                let n = size as usize;
                let raw = &self.data[data_pos..data_pos + n.min(self.data.len() - data_pos)];
                if let Some(p) = parse_pax_path(raw) {
                    self.pax_path = Some(p);
                }
                continue;
            }

            let mut name = header_name(&block);
            if let Some(p) = self.pax_path.take() {
                name = p;
            } else if let Some(p) = self.long_name.take() {
                name = p;
            }
            name = name.replace('\\', "/");
            let is_dir = typeflag == b'5' || name.ends_with('/');
            let name = name.trim_end_matches('/').to_string();
            if name.is_empty() {
                continue;
            }
            return Ok(Some((
                TarEntry {
                    name,
                    size,
                    is_dir,
                    typeflag,
                },
                data_pos,
            )));
        }
    }
}

fn parse_pax_path(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    for line in text.split('\n') {
        if let Some(rest) = line.split_once(' ')
            && let Some(path) = rest.1.strip_prefix("path=")
        {
            return Some(path.to_string());
        }
    }
    None
}

pub fn list_tar(path: &Path) -> Result<Vec<TarEntry>, String> {
    let data = load_tar_bytes(path)?;
    let mut it = TarIter {
        data: &data,
        pos: 0,
        long_name: None,
        pax_path: None,
    };
    let mut out = Vec::new();
    while let Some((entry, _)) = it.next_entry()? {
        if out.len() >= MAX_ARCHIVE_ENTRIES {
            return Err(format!("TAR has more than {MAX_ARCHIVE_ENTRIES} entries"));
        }
        out.push(entry);
    }
    Ok(out)
}

pub fn extract_tar_member(path: &Path, inner: &str) -> Result<Vec<u8>, String> {
    let want = normalize_inner(inner)?;
    let data = load_tar_bytes(path)?;
    let mut it = TarIter {
        data: &data,
        pos: 0,
        long_name: None,
        pax_path: None,
    };
    while let Some((entry, data_pos)) = it.next_entry()? {
        if entry.is_dir {
            continue;
        }
        if normalize_inner(&entry.name).ok().as_deref() != Some(want.as_str()) {
            continue;
        }
        if entry.size as usize > MAX_EXTRACT_BYTES {
            return Err(format!(
                "TAR member size {} exceeds {MAX_EXTRACT_BYTES} byte limit",
                entry.size
            ));
        }
        let end = data_pos + entry.size as usize;
        if end > data.len() {
            return Err("truncated TAR member payload".into());
        }
        return Ok(data[data_pos..end].to_vec());
    }
    Err(format!("TAR member not found: {want}"))
}

pub fn is_tar_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 262 && (&bytes[257..262] == b"ustar" || &bytes[257..263] == b"ustar ")
}

pub fn is_gzip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1F, 0x8B])
}
