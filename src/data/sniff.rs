//! Format sniffing for data-role types. Integrator plugs this into `Format::detect`.

use std::path::Path;

use super::pathutil::looks_like_env_filename;
use super::sevenz::is_7z_magic;
use super::tar::{is_gzip_magic, is_tar_magic};
use super::zip::is_zip_magic;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataKind {
    Zip,
    Tar,
    TarGz,
    SevenZ,
    Sqlite,
    Env,
    Hex,
}

impl DataKind {
    pub fn label(self) -> &'static str {
        match self {
            DataKind::Zip => "ZIP",
            DataKind::Tar => "TAR",
            DataKind::TarGz => "TGZ",
            DataKind::SevenZ => "7Z",
            DataKind::Sqlite => "SQL",
            DataKind::Env => "ENV",
            DataKind::Hex => "HEX",
        }
    }
}

pub fn is_sqlite_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"SQLite format 3\0")
}

pub fn is_env_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(looks_like_env_filename)
}

fn ext_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
}

fn name_lower(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
}

/// Detect a data-role kind from path and/or leading magic bytes.
pub fn kind_from_path_and_magic(path: Option<&Path>, bytes: &[u8]) -> Option<DataKind> {
    if let Some(p) = path {
        if is_env_path(p) {
            return Some(DataKind::Env);
        }
        if let Some(name) = name_lower(p) {
            if name.ends_with(".tar.gz") || name.ends_with(".tgz") || name.ends_with(".tar.gzip") {
                return Some(DataKind::TarGz);
            }
        }
        if let Some(ext) = ext_lower(p) {
            match ext.as_str() {
                "zip" | "jar" | "apk" => return Some(DataKind::Zip),
                "tar" => return Some(DataKind::Tar),
                "tgz" => return Some(DataKind::TarGz),
                "7z" => return Some(DataKind::SevenZ),
                "sqlite" | "sqlite3" | "db" => {
                    if bytes.is_empty() || is_sqlite_magic(bytes) {
                        return Some(DataKind::Sqlite);
                    }
                }
                _ => {}
            }
        }
    }

    if is_zip_magic(bytes) {
        return Some(DataKind::Zip);
    }
    if is_7z_magic(bytes) {
        return Some(DataKind::SevenZ);
    }
    if is_sqlite_magic(bytes) {
        return Some(DataKind::Sqlite);
    }
    if is_tar_magic(bytes) {
        return Some(DataKind::Tar);
    }
    if is_gzip_magic(bytes)
        && path.is_some_and(|p| {
            name_lower(p).is_some_and(|n| n.ends_with(".tar.gz") || n.ends_with(".tgz"))
        })
    {
        return Some(DataKind::TarGz);
    }
    None
}

pub fn kind_from_path(path: &Path) -> Option<DataKind> {
    kind_from_path_and_magic(Some(path), &[])
}

pub fn sniff_bytes(bytes: &[u8]) -> Option<DataKind> {
    kind_from_path_and_magic(None, bytes)
}

/// Non-UTF-8 payloads that are not images should open as hex after integration.
pub fn should_open_as_hex(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    if sniff_bytes(bytes).is_some() {
        return false;
    }
    std::str::from_utf8(bytes).is_err()
}
