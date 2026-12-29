//! Actions emitted by nav widgets. The integrator maps these onto host
//! `OpenRequest` / `ViewerAction` without nav touching central files.

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavAction {
    None,
    Copy {
        label: String,
        text: String,
    },
    Status(String),
    /// Open or preview a local path. `preview` means do not pin a tab.
    OpenPath {
        path: PathBuf,
        line: Option<usize>,
        column: Option<usize>,
        preview: bool,
        new_tab: bool,
    },
    Jump {
        path: PathBuf,
        line: usize,
        column: Option<usize>,
    },
}

impl NavAction {
    pub fn open_file(path: PathBuf) -> Self {
        Self::OpenPath {
            path,
            line: None,
            column: None,
            preview: false,
            new_tab: true,
        }
    }

    pub fn preview_file(path: PathBuf) -> Self {
        Self::OpenPath {
            path,
            line: None,
            column: None,
            preview: true,
            new_tab: false,
        }
    }

    pub fn open_at(path: PathBuf, line: usize, column: Option<usize>) -> Self {
        Self::OpenPath {
            path,
            line: Some(line.max(1)),
            column,
            preview: false,
            new_tab: true,
        }
    }
}
