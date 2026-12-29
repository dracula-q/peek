//! ZIP listing and single-member extraction without unpacking the whole archive.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::inflate::inflate;
use super::limits::{
    MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_FILE_BYTES, MAX_CENTRAL_DIR_BYTES, MAX_EXTRACT_BYTES,
};
use super::pathutil::normalize_inner;

const SIG_LOCAL: u32 = 0x0403_4B50;
const SIG_CENTRAL: u32 = 0x0201_4B50;
const SIG_EOCD: u32 = 0x0605_4B50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4B50;
const SIG_ZIP64_LOC: u32 = 0x0706_4B50;

#[derive(Debug, Clone)]
pub struct ZipEntry {
    pub name: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub method: u16,
    pub flags: u16,
    pub local_header_offset: u64,
    pub is_dir: bool,
    pub encrypted: bool,
}

fn u16_le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32_le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
fn u64_le(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

fn find_eocd(tail: &[u8], file_len: u64, tail_off: u64) -> Result<usize, String> {
    if tail.len() < 22 {
        return Err("ZIP too small".into());
    }
    for i in (0..=tail.len() - 22).rev() {
        if u32_le(tail, i) != SIG_EOCD {
            continue;
        }
        let comment_len = u16_le(tail, i + 20) as usize;
        if i + 22 + comment_len == tail.len() {
            let _ = (file_len, tail_off);
            return Ok(i);
        }
    }
    Err("ZIP end of central directory not found".into())
}

fn read_exact_at(file: &mut File, offset: u64, buf: &mut [u8]) -> Result<(), String> {
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("ZIP seek: {e}"))?;
    file.read_exact(buf).map_err(|e| format!("ZIP read: {e}"))?;
    Ok(())
}

fn zip64_extra(
    extra: &[u8],
    need_uncomp: bool,
    need_comp: bool,
    need_off: bool,
) -> (Option<u64>, Option<u64>, Option<u64>) {
    let mut i = 0;
    while i + 4 <= extra.len() {
        let id = u16_le(extra, i);
        let sz = u16_le(extra, i + 2) as usize;
        i += 4;
        if i + sz > extra.len() {
            break;
        }
        if id == 0x0001 {
            let block = &extra[i..i + sz];
            let mut p = 0;
            let mut uncomp = None;
            let mut comp = None;
            let mut off = None;
            if need_uncomp && p + 8 <= block.len() {
                uncomp = Some(u64_le(block, p));
                p += 8;
            }
            if need_comp && p + 8 <= block.len() {
                comp = Some(u64_le(block, p));
                p += 8;
            }
            if need_off && p + 8 <= block.len() {
                off = Some(u64_le(block, p));
            }
            return (uncomp, comp, off);
        }
        i += sz;
    }
    (None, None, None)
}

pub fn list_zip(path: &Path) -> Result<Vec<ZipEntry>, String> {
    let mut file = File::open(path).map_err(|e| format!("open ZIP: {e}"))?;
    let file_len = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("ZIP size: {e}"))?;
    if file_len > MAX_ARCHIVE_FILE_BYTES {
        return Err(format!(
            "ZIP larger than {} byte limit",
            MAX_ARCHIVE_FILE_BYTES
        ));
    }
    if file_len < 22 {
        return Err("not a ZIP archive".into());
    }
    let tail_len = file_len.min(22 + 65535) as usize;
    let tail_off = file_len - tail_len as u64;
    let mut tail = vec![0u8; tail_len];
    read_exact_at(&mut file, tail_off, &mut tail)?;
    let eocd_rel = find_eocd(&tail, file_len, tail_off)?;
    let eocd = &tail[eocd_rel..];
    let mut entries_total = u16_le(eocd, 10) as u64;
    let mut cd_size = u32_le(eocd, 12) as u64;
    let mut cd_offset = u32_le(eocd, 16) as u64;

    if entries_total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF {
        let eocd_abs = tail_off + eocd_rel as u64;
        if eocd_abs >= 20 {
            let mut loc = [0u8; 20];
            if read_exact_at(&mut file, eocd_abs - 20, &mut loc).is_ok()
                && u32_le(&loc, 0) == SIG_ZIP64_LOC
            {
                let z64_off = u64_le(&loc, 8);
                let mut hdr = [0u8; 56];
                read_exact_at(&mut file, z64_off, &mut hdr)?;
                if u32_le(&hdr, 0) != SIG_ZIP64_EOCD {
                    return Err("ZIP64 EOCD missing".into());
                }
                entries_total = u64_le(&hdr, 32);
                cd_size = u64_le(&hdr, 40);
                cd_offset = u64_le(&hdr, 48);
            }
        }
    }

    if entries_total as usize > MAX_ARCHIVE_ENTRIES {
        return Err(format!(
            "ZIP has {entries_total} entries (limit {MAX_ARCHIVE_ENTRIES})"
        ));
    }
    if cd_size as usize > MAX_CENTRAL_DIR_BYTES {
        return Err(format!(
            "ZIP central directory exceeds {MAX_CENTRAL_DIR_BYTES} bytes"
        ));
    }
    if cd_offset.saturating_add(cd_size) > file_len {
        return Err("ZIP central directory out of range".into());
    }

    let mut cd = vec![0u8; cd_size as usize];
    read_exact_at(&mut file, cd_offset, &mut cd)?;

    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 46 <= cd.len() && out.len() < entries_total as usize {
        if u32_le(&cd, pos) != SIG_CENTRAL {
            break;
        }
        let flags = u16_le(&cd, pos + 8);
        let method = u16_le(&cd, pos + 10);
        let mut comp = u32_le(&cd, pos + 20) as u64;
        let mut uncomp = u32_le(&cd, pos + 24) as u64;
        let name_len = u16_le(&cd, pos + 28) as usize;
        let extra_len = u16_le(&cd, pos + 30) as usize;
        let comment_len = u16_le(&cd, pos + 32) as usize;
        let mut local_off = u32_le(&cd, pos + 42) as u64;
        let name_start = pos + 46;
        let extra_start = name_start + name_len;
        let next = extra_start + extra_len + comment_len;
        if next > cd.len() {
            return Err("truncated ZIP central directory".into());
        }
        let name_bytes = &cd[name_start..name_start + name_len];
        let extra = &cd[extra_start..extra_start + extra_len];
        let (z_un, z_c, z_off) = zip64_extra(
            extra,
            uncomp == 0xFFFF_FFFF,
            comp == 0xFFFF_FFFF,
            local_off == 0xFFFF_FFFF,
        );
        if let Some(v) = z_un {
            uncomp = v;
        }
        if let Some(v) = z_c {
            comp = v;
        }
        if let Some(v) = z_off {
            local_off = v;
        }
        let raw_name = String::from_utf8_lossy(name_bytes).replace('\\', "/");
        let is_dir = raw_name.ends_with('/');
        let name = if is_dir {
            raw_name.trim_end_matches('/').to_string()
        } else {
            raw_name
        };
        if !name.is_empty() {
            out.push(ZipEntry {
                name,
                compressed_size: comp,
                uncompressed_size: uncomp,
                method,
                flags,
                local_header_offset: local_off,
                is_dir,
                encrypted: flags & 1 != 0,
            });
        }
        pos = next;
    }
    Ok(out)
}

pub fn extract_zip_member(path: &Path, inner: &str) -> Result<Vec<u8>, String> {
    let want = normalize_inner(inner)?;
    let entries = list_zip(path)?;
    let entry = entries
        .iter()
        .find(|e| normalize_inner(&e.name).ok().as_deref() == Some(want.as_str()) && !e.is_dir)
        .ok_or_else(|| format!("ZIP member not found: {want}"))?;
    if entry.encrypted {
        return Err("encrypted ZIP members are not supported".into());
    }
    if entry.uncompressed_size as usize > MAX_EXTRACT_BYTES {
        return Err(format!(
            "ZIP member uncompressed size {} exceeds {} byte limit",
            entry.uncompressed_size, MAX_EXTRACT_BYTES
        ));
    }
    if entry.compressed_size as usize > MAX_EXTRACT_BYTES.saturating_mul(2) {
        return Err("ZIP member compressed size exceeds limit".into());
    }

    let mut file = File::open(path).map_err(|e| format!("open ZIP: {e}"))?;
    let mut local = [0u8; 30];
    read_exact_at(&mut file, entry.local_header_offset, &mut local)?;
    if u32_le(&local, 0) != SIG_LOCAL {
        return Err("ZIP local header missing".into());
    }
    let name_len = u16_le(&local, 26) as u64;
    let extra_len = u16_le(&local, 28) as u64;
    let data_off = entry
        .local_header_offset
        .saturating_add(30)
        .saturating_add(name_len)
        .saturating_add(extra_len);
    let mut compressed = vec![0u8; entry.compressed_size as usize];
    read_exact_at(&mut file, data_off, &mut compressed)?;

    match entry.method {
        0 => {
            if compressed.len() > MAX_EXTRACT_BYTES {
                return Err("stored ZIP member exceeds extract limit".into());
            }
            Ok(compressed)
        }
        8 => inflate(&compressed, MAX_EXTRACT_BYTES),
        other => Err(format!("unsupported ZIP compression method {other}")),
    }
}

pub fn is_zip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"PK\x07\x08")
}
