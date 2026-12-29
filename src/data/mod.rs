//! Data-role handlers: archives, SQLite, hex, `.env`, structured transforms.
//!
//! Integrator: add `pub mod data;` to `src/lib.rs`, then dispatch using
//! [`sniff::kind_from_path_and_magic`]. See `docs/role-data.md`.

pub mod action;
pub mod archive;
pub mod cmd;
pub mod crc;
pub mod envfile;
pub mod hex;
pub mod inflate;
pub mod limits;
pub mod pathutil;
pub mod sevenz;
pub mod sniff;
pub mod sqlite;
pub mod tar;
pub mod transform;
pub mod viewers;
pub mod zip;

pub use action::{CommandSpec, DataAction, DataOpen, commands};
pub use archive::{ArchiveEntry, ArchiveKind, extract_member, list_archive};
pub use envfile::{EnvEntry, parse_env};
pub use sniff::{
    DataKind, kind_from_path, kind_from_path_and_magic, should_open_as_hex, sniff_bytes,
};
pub use transform::{SourceFormat, TargetFormat, convert};
pub use viewers::{ArchiveViewer, EnvViewer, HexViewer, SqliteViewer, TransformPanel};
