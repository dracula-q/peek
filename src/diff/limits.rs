//! Resource caps for diff, blame, history and git output.

/// Maximum bytes read from a single local file for diff/blame source.
pub const MAX_DIFF_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// Maximum lines per side after splitting.
pub const MAX_DIFF_LINES: usize = 200_000;

/// Maximum captured stdout/stderr from a git subprocess.
pub const MAX_GIT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// Maximum commits listed in file history.
pub const MAX_HISTORY_COMMITS: usize = 400;

/// Intra-line highlighting is skipped for longer lines.
pub const MAX_INTRA_LINE_CHARS: usize = 4_000;

/// Unchanged context kept around each hunk when folding is on.
pub const DEFAULT_CONTEXT: usize = 3;

/// LCS table cell budget after prefix/suffix trim (`n * m`).
pub const LCS_CELL_BUDGET: usize = 2_000_000;

/// Bytes inspected for a NUL to treat a buffer as binary.
pub const BINARY_SNIFF_BYTES: usize = 8_192;
