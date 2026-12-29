//! File, structural and git diff viewers for peek.
//!
//! Integrator: add `pub mod diff;` to `src/lib.rs`, then construct
//! [`DiffViewer`] from CLI flags. No extra crates are required.

pub mod algo;
pub mod git;
pub mod io;
pub mod limits;
pub mod structural;
pub mod viewer;

use std::path::Path;

use crate::host::{GutterMark as HostGutterMark, GutterMarkKind as HostGutterMarkKind};

pub use crate::commands::CommandSpec;
pub use algo::{AlignKind, AlignRow, DiffStats, Edit, compute_alignment, diff_lines, split_lines};
pub use git::{
    BlameLine, GitError, GitFileChange, GutterKind, GutterMark, HistoryEntry, blame_file,
    file_history, git_available, gutter_marks_for_file, parse_blame_porcelain, parse_history,
    parse_porcelain_z, parse_unified_gutter, status_changes, validate_rev,
};
pub use io::{LoadedText, is_binary_bytes, load_path};
pub use limits::{
    DEFAULT_CONTEXT, MAX_DIFF_FILE_BYTES, MAX_DIFF_LINES, MAX_GIT_OUTPUT_BYTES, MAX_HISTORY_COMMITS,
};
pub use structural::{
    StructChange, StructFormat, StructKind, compare_texts, detect_struct_format, parse_structured,
    structural_diff, structurally_equal,
};
pub use viewer::{DiffRequest, DiffViewer};

pub fn commands() -> &'static [CommandSpec] {
    &[
        CommandSpec {
            id: "diff.files",
            title: "Compare two files",
            keys: "",
        },
        CommandSpec {
            id: "diff.git",
            title: "Git: uncommitted changes",
            keys: "",
        },
        CommandSpec {
            id: "diff.blame",
            title: "Git: blame current file",
            keys: "",
        },
        CommandSpec {
            id: "diff.history",
            title: "Git: file history",
            keys: "",
        },
        CommandSpec {
            id: "diff.toggle_orientation",
            title: "Diff: toggle side-by-side / unified",
            keys: "Tab",
        },
        CommandSpec {
            id: "diff.toggle_structural",
            title: "Diff: toggle structural JSON/YAML",
            keys: "t",
        },
        CommandSpec {
            id: "diff.next_hunk",
            title: "Diff: next change",
            keys: "}",
        },
        CommandSpec {
            id: "diff.prev_hunk",
            title: "Diff: previous change",
            keys: "{",
        },
        CommandSpec {
            id: "diff.toggle_fold",
            title: "Diff: toggle context folding",
            keys: "z",
        },
    ]
}

/// `.diff` / `.patch` stay ordinary text unless the user asked for `--diff`.
pub fn kind_from_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "diff" | "patch"))
}

pub fn open_files(old: &Path, new: &Path) -> DiffViewer {
    DiffViewer::from_paths(old, new, &crate::limits::Limits::default())
}

pub fn open_git(cwd: &Path) -> DiffViewer {
    DiffViewer::open(DiffRequest::Git {
        cwd: cwd.to_path_buf(),
    })
}

pub fn open_blame(path: &Path) -> DiffViewer {
    DiffViewer::open(DiffRequest::Blame {
        path: path.to_path_buf(),
    })
}

pub fn open_history(path: &Path, commit: Option<&str>) -> DiffViewer {
    DiffViewer::open(DiffRequest::History {
        path: path.to_path_buf(),
        commit: commit.map(ToOwned::to_owned),
    })
}

/// Convert role gutter marks into the host type used by TextViewer.
pub fn host_gutter_marks(path: &Path) -> Result<Vec<HostGutterMark>, git::GitError> {
    let marks = gutter_marks_for_file(path)?;
    Ok(marks
        .into_iter()
        .map(|m| HostGutterMark {
            line: m.line,
            kind: match m.kind {
                GutterKind::Added => HostGutterMarkKind::Added,
                GutterKind::Removed => HostGutterMarkKind::Removed,
                GutterKind::Changed => HostGutterMarkKind::Changed,
            },
        })
        .collect())
}
