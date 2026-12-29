//! Test-only module root so `tests/role_docs.rs` can compile docs before
//! the integrator adds `pub mod docs` to `src/lib.rs`.
//! The library entry point remains `src/docs/mod.rs`.

#![allow(dead_code)]

pub mod compat {
    pub use peek::commands::CommandSpec;
    pub use peek::data::cmd::run_capture_timeout;
    pub use peek::format::Format;
    pub use peek::highlight::highlight_code;
    pub use peek::theme::{Theme, ThemeName};
    pub use peek::viewers::ViewerAction;
}

#[path = "detect.rs"]
pub mod detect;
#[path = "docx.rs"]
pub mod docx;
#[path = "inflate.rs"]
pub mod inflate;
#[path = "limits.rs"]
pub mod limits;
#[path = "markdown_lite.rs"]
pub mod markdown_lite;
#[path = "notebook.rs"]
pub mod notebook;
#[path = "ods.rs"]
pub mod ods;
#[path = "pdf.rs"]
pub mod pdf;
#[path = "sheet.rs"]
pub mod sheet;
#[path = "tools.rs"]
pub mod tools;
#[path = "viewer.rs"]
pub mod viewer;
#[path = "xlsx.rs"]
pub mod xlsx;
#[path = "xml.rs"]
pub mod xml;
#[path = "zip.rs"]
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
