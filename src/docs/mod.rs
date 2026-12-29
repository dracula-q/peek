//! Document viewers: PDF, DOCX, XLSX/ODS, Jupyter notebooks.
//!
//! Integrator: add `pub mod docs;` to `src/lib.rs` and dispatch from `Format` /
//! `DocumentTab` using [`kind_from_path`] / [`sniff_docs`]. Binary office/PDF
//! files must be opened from raw bytes, not UTF-8 `DocumentTab::from_file`.

pub mod compat;
pub mod detect;
pub mod docx;
pub mod inflate;
pub mod limits;
pub mod markdown_lite;
pub mod notebook;
pub mod ods;
pub mod pdf;
pub mod sheet;
pub mod tools;
pub mod viewer;
pub mod xlsx;
pub mod xml;
pub mod zip;

pub use compat::CommandSpec;
pub use detect::{DocsKind, kind_from_path, sniff_docs};
pub use viewer::DocsViewer;

pub fn commands() -> &'static [CommandSpec] {
    &[
        CommandSpec {
            id: "docs.pdf.next-page",
            title: "PDF: следующая страница",
            keys: "Right",
        },
        CommandSpec {
            id: "docs.pdf.prev-page",
            title: "PDF: предыдущая страница",
            keys: "Left",
        },
        CommandSpec {
            id: "docs.pdf.toggle-mode",
            title: "PDF: текст / графика",
            keys: "t",
        },
        CommandSpec {
            id: "docs.sheet.next",
            title: "Таблица: следующий лист",
            keys: "Tab",
        },
        CommandSpec {
            id: "docs.sheet.prev",
            title: "Таблица: предыдущий лист",
            keys: "Shift-Tab",
        },
        CommandSpec {
            id: "docs.search",
            title: "Документ: поиск",
            keys: "/",
        },
    ]
}

/// `-f` aliases the integrator should accept.
pub fn format_aliases() -> &'static [&'static str] {
    &["pdf", "docx", "xlsx", "ods", "ipynb"]
}
