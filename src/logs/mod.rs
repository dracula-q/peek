//! Streaming logs and bounded large-file viewing.
//!
//! Integrator: add `pub mod logs;` to `src/lib.rs`, then replace the fallback
//! follow viewer with [`LogViewer`]. Ordinary `peek file.log` stays Text.
//! Short stdin snapshots stay on `DocumentTab::from_stdin_bytes`.
//!
//! See `docs/role-logs.md` for CLI, keys, limits and wiring.

pub mod cmds;
pub mod filter;
pub mod fold;
pub mod level;
pub mod limits;
pub mod parse;
pub mod ring;
pub mod search;
pub mod source;
pub mod viewer;

use std::path::Path;

pub use cmds::commands;
pub use filter::LevelFilter;
pub use fold::{FoldedRow, fold_repeats};
pub use level::LogLevel;
pub use limits::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_LINE_BYTES, DEFAULT_MAX_LINES, DEFAULT_STDIN_SNAPSHOT_LIMIT,
    DEFAULT_TAIL_BYTES, DEFAULT_WINDOW_BYTES, LogLimits, STDIN_SNAPSHOT_WAIT_MS,
    stdin_keeps_snapshot,
};
pub use parse::{ParsedLine, detect_level, extract_json, parse_log_line, pretty_json, strip_ansi};
pub use ring::{LogLine, LogRing};
pub use search::{Matcher, SearchHit, search_file_bounded, search_ring};
pub use source::{FileIndex, IndexedLine, LineAssembler};
pub use viewer::LogViewer;

/// `.log` without `--log` / `--follow` is still Text. This helper only reports
/// a conventional log suffix for the integrator; it must not change `Format::detect`.
pub fn kind_from_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
}
