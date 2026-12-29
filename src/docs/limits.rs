//! Resource limits for document viewers. Exceeding a limit fails with a message.

/// Maximum on-disk / in-memory document size accepted by docs viewers.
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;

/// Maximum decompressed size of a single ZIP/PDF stream.
pub const MAX_STREAM_BYTES: usize = 32 * 1024 * 1024;

/// Maximum total decompressed bytes kept from one archive.
pub const MAX_ARCHIVE_TOTAL_BYTES: usize = 64 * 1024 * 1024;

/// Maximum number of ZIP entries scanned.
pub const MAX_ZIP_ENTRIES: usize = 4096;

/// Maximum XML payload parsed from an office document.
pub const MAX_XML_BYTES: usize = 16 * 1024 * 1024;

/// Maximum PDF pages tracked.
pub const MAX_PDF_PAGES: usize = 5000;

/// Cached rendered PDF pages.
pub const PDF_PAGE_CACHE: usize = 3;

/// Spreadsheet row/column caps.
pub const MAX_SHEET_ROWS: usize = 100_000;
pub const MAX_SHEET_COLS: usize = 256;
pub const MAX_SHEETS: usize = 64;
pub const MAX_CELL_CHARS: usize = 4096;

/// Repeated ODS rows/cols above this are treated as a bomb and clamped with a warning.
pub const MAX_ODS_REPEAT: usize = 10_000;

/// Notebook limits.
pub const MAX_NOTEBOOK_CELLS: usize = 5000;
pub const MAX_NOTEBOOK_OUTPUT_CHARS: usize = 200_000;
pub const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;

/// External helper timeout.
pub const TOOL_TIMEOUT_SECS: u64 = 20;

/// Cap on captured stdout of optional document helpers (`pdftotext`, `mutool`, …).
/// Matches the data-role helper cap so a large PDF text dump cannot grow without bound.
pub const MAX_TOOL_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// Cap on stored stderr of optional document helpers. Extra bytes are drained.
pub const MAX_TOOL_STDERR_BYTES: usize = 64 * 1024;

/// Default PDF raster DPI at 100% zoom.
pub const PDF_BASE_DPI: u32 = 110;
pub const PDF_MIN_DPI: u32 = 48;
pub const PDF_MAX_DPI: u32 = 220;
