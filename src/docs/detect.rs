//! Format detection for PDF, Office documents and Jupyter notebooks.

use std::path::Path;

use super::compat::Format;
use super::zip::ZipArchive;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocsKind {
    Pdf,
    Docx,
    Xlsx,
    Ods,
    Ipynb,
}

impl DocsKind {
    pub fn label(self) -> &'static str {
        match self {
            DocsKind::Pdf => "PDF",
            DocsKind::Docx => "DOCX",
            DocsKind::Xlsx => "XLSX",
            DocsKind::Ods => "ODS",
            DocsKind::Ipynb => "IPYNB",
        }
    }

    pub fn cli_name(self) -> &'static str {
        match self {
            DocsKind::Pdf => "pdf",
            DocsKind::Docx => "docx",
            DocsKind::Xlsx => "xlsx",
            DocsKind::Ods => "ods",
            DocsKind::Ipynb => "ipynb",
        }
    }

    pub fn to_format(self) -> Format {
        match self {
            DocsKind::Pdf => Format::Pdf,
            DocsKind::Docx => Format::Docx,
            DocsKind::Xlsx => Format::Xlsx,
            DocsKind::Ods => Format::Ods,
            DocsKind::Ipynb => Format::Ipynb,
        }
    }

    pub fn from_format(format: Format) -> Option<Self> {
        match format {
            Format::Pdf => Some(DocsKind::Pdf),
            Format::Docx => Some(DocsKind::Docx),
            Format::Xlsx => Some(DocsKind::Xlsx),
            Format::Ods => Some(DocsKind::Ods),
            Format::Ipynb => Some(DocsKind::Ipynb),
            _ => None,
        }
    }
}

pub fn kind_from_path(path: &Path) -> Option<DocsKind> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;
    match ext.as_str() {
        "pdf" => Some(DocsKind::Pdf),
        "docx" | "docm" => Some(DocsKind::Docx),
        "xlsx" | "xlsm" => Some(DocsKind::Xlsx),
        "ods" => Some(DocsKind::Ods),
        "ipynb" => Some(DocsKind::Ipynb),
        _ => None,
    }
}

pub fn sniff_docs(bytes: &[u8]) -> Option<DocsKind> {
    if bytes.starts_with(b"%PDF") {
        return Some(DocsKind::Pdf);
    }
    if looks_like_ipynb(bytes) {
        return Some(DocsKind::Ipynb);
    }
    if bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) || bytes.starts_with(&[0x50, 0x4B, 0x05, 0x06])
    {
        return sniff_office_zip(bytes);
    }
    None
}

fn looks_like_ipynb(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') {
        return false;
    }
    let sample = if trimmed.len() > 8192 {
        &trimmed[..8192]
    } else {
        trimmed
    };
    sample.contains("\"nbformat\"") && sample.contains("\"cells\"")
}

fn sniff_office_zip(bytes: &[u8]) -> Option<DocsKind> {
    let archive = ZipArchive::parse(bytes).ok()?;
    if let Ok(Some(mime)) = archive.read_optional("mimetype") {
        let mime = String::from_utf8_lossy(&mime);
        if mime.contains("opendocument.spreadsheet") {
            return Some(DocsKind::Ods);
        }
    }
    if archive.contains("word/document.xml") {
        return Some(DocsKind::Docx);
    }
    if archive.contains("xl/workbook.xml") {
        return Some(DocsKind::Xlsx);
    }
    if archive.contains("content.xml") {
        if let Ok(content) = archive.read("content.xml") {
            let text = String::from_utf8_lossy(&content);
            if text.contains("office:spreadsheet") || text.contains("table:table") {
                return Some(DocsKind::Ods);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::zip::build_store_zip;
    use super::*;
    use std::path::Path;

    #[test]
    fn detects_extensions() {
        assert_eq!(kind_from_path(Path::new("a.PDF")), Some(DocsKind::Pdf));
        assert_eq!(kind_from_path(Path::new("n.ipynb")), Some(DocsKind::Ipynb));
        assert_eq!(kind_from_path(Path::new("t.xlsx")), Some(DocsKind::Xlsx));
        assert_eq!(kind_from_path(Path::new("readme.md")), None);
    }

    #[test]
    fn sniffs_pdf_and_notebook() {
        assert_eq!(sniff_docs(b"%PDF-1.4\n"), Some(DocsKind::Pdf));
        let nb = br#"{"nbformat": 4, "cells": [], "metadata": {}}"#;
        assert_eq!(sniff_docs(nb), Some(DocsKind::Ipynb));
    }

    #[test]
    fn sniffs_docx_zip() {
        let zip = build_store_zip(&[
            ("[Content_Types].xml", b"<Types/>"),
            ("word/document.xml", b"<w:document/>"),
        ]);
        assert_eq!(sniff_docs(&zip), Some(DocsKind::Docx));
    }
}
