//! 7z listing/extraction via optional `7z` / `7zz` / `7za` on PATH.

use std::path::Path;

use super::cmd::{first_available, run_capture, safe_cli_path};
use super::limits::{MAX_ARCHIVE_ENTRIES, MAX_CMD_OUTPUT_BYTES, MAX_EXTRACT_BYTES};
use super::pathutil::normalize_inner;

#[derive(Debug, Clone)]
pub struct SevenZipEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

pub fn sevenz_bin() -> Result<String, String> {
    first_available(&["7z", "7zz", "7za"])
        .map(|(name, _)| name)
        .ok_or_else(|| {
            "7z is not installed (need 7z, 7zz or 7za in PATH to list .7z archives)".into()
        })
}

pub fn is_7z_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C])
}

pub fn list_7z(path: &Path) -> Result<Vec<SevenZipEntry>, String> {
    let bin = sevenz_bin()?;
    let archive = safe_cli_path(path);
    let archive_s = archive.to_string_lossy();
    let out = run_capture(
        &bin,
        &["l", "-slt", "-ba", "--", archive_s.as_ref()],
        MAX_CMD_OUTPUT_BYTES,
    )?;
    if !out.status_ok {
        return Err(if out.stderr.is_empty() {
            format!("{bin} failed to list archive")
        } else {
            out.stderr
        });
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_size = 0u64;
    let mut cur_dir = false;
    let flush = |entries: &mut Vec<SevenZipEntry>,
                 cur_path: &mut Option<String>,
                 cur_size: u64,
                 cur_dir: bool|
     -> Result<(), String> {
        if let Some(name) = cur_path.take()
            && !name.is_empty()
        {
            if entries.len() >= MAX_ARCHIVE_ENTRIES {
                return Err(format!("7z has more than {MAX_ARCHIVE_ENTRIES} entries"));
            }
            entries.push(SevenZipEntry {
                name,
                size: cur_size,
                is_dir: cur_dir,
            });
        }
        Ok(())
    };

    for line in text.lines() {
        if line.is_empty() {
            flush(&mut entries, &mut cur_path, cur_size, cur_dir)?;
            cur_size = 0;
            cur_dir = false;
            continue;
        }
        if let Some(v) = line.strip_prefix("Path = ") {
            if cur_path.is_some() {
                flush(&mut entries, &mut cur_path, cur_size, cur_dir)?;
                cur_size = 0;
                cur_dir = false;
            }
            cur_path = Some(v.replace('\\', "/"));
        } else if let Some(v) = line.strip_prefix("Size = ") {
            cur_size = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("Folder = ") {
            cur_dir = v.trim() == "+";
        } else if let Some(v) = line.strip_prefix("Attributes = ") {
            if v.contains('D') {
                cur_dir = true;
            }
        }
    }
    flush(&mut entries, &mut cur_path, cur_size, cur_dir)?;
    Ok(entries)
}

pub fn extract_7z_member(path: &Path, inner: &str) -> Result<Vec<u8>, String> {
    let want = normalize_inner(inner)?;
    let bin = sevenz_bin()?;
    let archive = safe_cli_path(path);
    let archive_s = archive.to_string_lossy();
    // `-so` writes the member to stdout; `--` stops option parsing.
    let out = run_capture(
        &bin,
        &["e", "-so", "--", archive_s.as_ref(), want.as_str()],
        MAX_EXTRACT_BYTES,
    )?;
    if !out.status_ok {
        return Err(if out.stderr.is_empty() {
            format!("{bin} failed to extract {want}")
        } else {
            out.stderr
        });
    }
    if out.stdout.len() > MAX_EXTRACT_BYTES {
        return Err(format!(
            "7z member exceeds {MAX_EXTRACT_BYTES} byte extract limit"
        ));
    }
    Ok(out.stdout)
}
