//! Caps for directory trees, preview, project search and symbol extraction.
//! Ordinary `peek FILE` never consults these values.

/// Maximum filesystem entries kept in a project index or tree walk.
pub const MAX_TREE_ENTRIES: usize = 50_000;

/// Maximum directory depth while walking.
pub const MAX_TREE_DEPTH: usize = 48;

/// Bytes read for the instant preview pane.
pub const MAX_PREVIEW_BYTES: usize = 256 * 1024;

/// Lines shown in the instant preview pane.
pub const MAX_PREVIEW_LINES: usize = 400;

/// Files larger than this are skipped by project search (window not loaded).
pub const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Hard stop on collected search hits.
pub const MAX_SEARCH_MATCHES: usize = 2_000;

/// Hard stop on files opened during one search.
pub const MAX_SEARCH_FILES: usize = 20_000;

/// Bytes inspected to decide whether a file is binary.
pub const BINARY_SNIFF_BYTES: usize = 8 * 1024;

/// Maximum source size parsed for the code outline.
pub const MAX_SYMBOL_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Maximum bytes read from a single `.gitignore`.
pub const MAX_GITIGNORE_BYTES: usize = 256 * 1024;

/// Maximum gitignore rules kept in memory.
pub const MAX_GITIGNORE_RULES: usize = 8_192;

/// Maximum fuzzy results returned to the overlay.
pub const MAX_FUZZY_RESULTS: usize = 200;

/// Maximum outline symbols kept for one file.
pub const MAX_SYMBOLS: usize = 4_000;

/// Snippet length stored per search hit.
pub const MAX_SNIPPET_CHARS: usize = 240;
