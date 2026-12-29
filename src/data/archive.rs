//! Unified ZIP / TAR / 7z archive access.

use std::path::Path;

use super::pathutil::normalize_inner;
use super::sevenz::{extract_7z_member, list_7z};
use super::sniff::{DataKind, kind_from_path_and_magic};
use super::tar::{extract_tar_member, list_tar};
use super::zip::{extract_zip_member, list_zip};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    SevenZ,
}

impl ArchiveKind {
    pub fn label(self) -> &'static str {
        match self {
            ArchiveKind::Zip => "ZIP",
            ArchiveKind::Tar => "TAR",
            ArchiveKind::SevenZ => "7Z",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ArchiveEntry {
    pub name: String,
    pub size: u64,
    pub packed: Option<u64>,
    pub is_dir: bool,
    pub unsafe_path: bool,
}

pub fn archive_kind(path: &Path, magic: &[u8]) -> Option<ArchiveKind> {
    match kind_from_path_and_magic(Some(path), magic) {
        Some(DataKind::Zip) => Some(ArchiveKind::Zip),
        Some(DataKind::Tar | DataKind::TarGz) => Some(ArchiveKind::Tar),
        Some(DataKind::SevenZ) => Some(ArchiveKind::SevenZ),
        _ => None,
    }
}

pub fn list_archive(path: &Path, kind: ArchiveKind) -> Result<Vec<ArchiveEntry>, String> {
    match kind {
        ArchiveKind::Zip => {
            let entries = list_zip(path)?;
            Ok(entries
                .into_iter()
                .map(|e| ArchiveEntry {
                    unsafe_path: normalize_inner(&e.name).is_err(),
                    name: e.name,
                    size: e.uncompressed_size,
                    packed: Some(e.compressed_size),
                    is_dir: e.is_dir,
                })
                .collect())
        }
        ArchiveKind::Tar => {
            let entries = list_tar(path)?;
            Ok(entries
                .into_iter()
                .map(|e| ArchiveEntry {
                    unsafe_path: normalize_inner(&e.name).is_err(),
                    name: e.name,
                    size: e.size,
                    packed: None,
                    is_dir: e.is_dir,
                })
                .collect())
        }
        ArchiveKind::SevenZ => {
            let entries = list_7z(path)?;
            Ok(entries
                .into_iter()
                .map(|e| ArchiveEntry {
                    unsafe_path: normalize_inner(&e.name).is_err(),
                    name: e.name,
                    size: e.size,
                    packed: None,
                    is_dir: e.is_dir,
                })
                .collect())
        }
    }
}

pub fn extract_member(path: &Path, kind: ArchiveKind, inner: &str) -> Result<Vec<u8>, String> {
    let safe = normalize_inner(inner)?;
    match kind {
        ArchiveKind::Zip => extract_zip_member(path, &safe),
        ArchiveKind::Tar => extract_tar_member(path, &safe),
        ArchiveKind::SevenZ => extract_7z_member(path, &safe),
    }
}
