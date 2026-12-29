//! Resource limits for archive, SQLite, hex, env and transform handlers.
//! Exceeding a limit returns an error message; the process stays alive.

/// Maximum archive file size considered for listing (bytes on disk).
pub const MAX_ARCHIVE_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Maximum ZIP central directory size loaded into memory.
pub const MAX_CENTRAL_DIR_BYTES: usize = 32 * 1024 * 1024;

/// Maximum number of archive members listed.
pub const MAX_ARCHIVE_ENTRIES: usize = 50_000;

/// Maximum uncompressed size of a nested file opened in Peek.
pub const MAX_EXTRACT_BYTES: usize = 32 * 1024 * 1024;

/// Maximum decompressed stream size while scanning tar.gz.
pub const MAX_TAR_SCAN_BYTES: usize = 64 * 1024 * 1024;

/// Maximum sqlite3 stdout captured for one query.
pub const MAX_SQLITE_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

/// Rows fetched per SQLite page.
pub const SQLITE_PAGE_ROWS: usize = 200;

/// Hex viewer window loaded around the cursor.
pub const HEX_WINDOW_BYTES: usize = 64 * 1024;

/// Bytes per hex dump line.
pub const HEX_LINE_BYTES: usize = 16;

/// Maximum .env file size parsed into the masking viewer.
pub const MAX_ENV_BYTES: usize = 4 * 1024 * 1024;

/// Maximum source size accepted by interactive transforms.
pub const MAX_TRANSFORM_BYTES: usize = 16 * 1024 * 1024;

/// Maximum preview text kept for a transform result.
pub const MAX_TRANSFORM_PREVIEW_BYTES: usize = 2 * 1024 * 1024;

/// Cap on captured stdout/stderr of optional helper tools.
pub const MAX_CMD_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// Cap on stored stderr of optional helper tools. Extra bytes are drained.
pub const MAX_CMD_STDERR_BYTES: usize = 64 * 1024;

/// Wall-clock timeout for sqlite3, 7z and similar data helpers.
pub const CMD_TIMEOUT_SECS: u64 = 20;
