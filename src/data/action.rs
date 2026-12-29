//! Host actions produced by data viewers and mapped onto `ViewerAction`.

use std::path::PathBuf;

use crate::open::{DocSource, OpenRequest};
use crate::viewers::ViewerAction;

#[derive(Debug, Clone)]
pub enum DataOpen {
    Nested {
        archive: PathBuf,
        inner: String,
    },
    Bytes {
        title: String,
        bytes: Vec<u8>,
        base_dir: Option<PathBuf>,
    },
}

#[derive(Debug, Clone)]
pub enum DataAction {
    None,
    Copy { label: String, text: String },
    Status(String),
    Open(DataOpen),
}

impl DataAction {
    pub fn to_viewer_action(&self) -> ViewerAction {
        match self {
            DataAction::None => ViewerAction::None,
            DataAction::Copy { label, text } => ViewerAction::Copy {
                label: label.clone(),
                text: text.clone(),
            },
            DataAction::Status(s) => ViewerAction::Status(s.clone()),
            DataAction::Open(DataOpen::Nested { archive, inner }) => {
                ViewerAction::Open(OpenRequest {
                    source: DocSource::Nested {
                        archive: archive.clone(),
                        inner: inner.clone(),
                    },
                    format: None,
                    line: None,
                    column: None,
                    anchor: None,
                    new_tab: true,
                    preview: false,
                })
            }
            DataAction::Open(DataOpen::Bytes {
                title,
                bytes,
                base_dir,
            }) => ViewerAction::Open(OpenRequest {
                source: DocSource::Memory {
                    title: title.clone(),
                    bytes: bytes.clone(),
                    base_dir: base_dir.clone(),
                },
                format: None,
                line: None,
                column: None,
                anchor: None,
                new_tab: true,
                preview: false,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub keys: &'static str,
}

pub fn commands() -> &'static [CommandSpec] {
    &[
        CommandSpec {
            id: "data.transform",
            title: "Преобразовать JSON/YAML/TOML/CSV",
            keys: "t",
        },
        CommandSpec {
            id: "data.archive.open",
            title: "Открыть выбранный файл архива",
            keys: "Enter",
        },
        CommandSpec {
            id: "data.sqlite.sql",
            title: "SQLite: read-only SQL",
            keys: ":",
        },
        CommandSpec {
            id: "data.env.reveal",
            title: "Показать/скрыть секрет .env",
            keys: "v",
        },
        CommandSpec {
            id: "data.hex.search",
            title: "Поиск в hex-просмотре",
            keys: "/",
        },
    ]
}
