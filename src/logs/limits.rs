//! Memory and I/O bounds for the log viewer.
//!
//! These limits keep multi-gigabyte files and unbounded pipes from being loaded
//! whole. Core may later re-export the stdin snapshot threshold from `limits.rs`;
//! until then the integrator should treat [`DEFAULT_STDIN_SNAPSHOT_LIMIT`] as the
//! logs-side default (16 MiB, inside the 8–32 MiB range from the architecture contract).

use crate::limits::Limits;

/// Default cap on retained log lines in the in-memory ring.
pub const DEFAULT_MAX_LINES: usize = 50_000;

/// Default cap on retained log payload bytes (UTF-8 text, not including struct overhead).
pub const DEFAULT_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Lines longer than this are split into bounded fragments so a single pathological
/// line cannot exhaust memory.
pub const DEFAULT_MAX_LINE_BYTES: usize = 64 * 1024;

/// Read size for file and pipe windows.
pub const DEFAULT_READ_CHUNK: usize = 64 * 1024;

/// Initial tail window when following a file (`peek --follow`).
pub const DEFAULT_TAIL_BYTES: u64 = 2 * 1024 * 1024;

/// Forward/backward paging window for large files opened with `peek --log`.
pub const DEFAULT_WINDOW_BYTES: u64 = 2 * 1024 * 1024;

/// If piped stdin reaches EOF at or below this size, keep the current snapshot path
/// (`DocumentTab::from_stdin_bytes`) so short JSON/CSV/Markdown/image pipes stay unchanged.
pub const DEFAULT_STDIN_SNAPSHOT_LIMIT: usize = 16 * 1024 * 1024;

/// How long the integrator may wait for a fast EOF before switching a live pipe to logs.
/// Core currently waits [`crate::limits::STDIN_SNAPSHOT_WAIT_MS`]; prefer the core value
/// when wiring stdin.
pub const STDIN_SNAPSHOT_WAIT_MS: u64 = 80;

/// Sparse line-offset table cap. When full, the stride doubles and entries compact.
pub const DEFAULT_MAX_INDEX_ENTRIES: usize = 8_192;

/// Initial stride of the sparse index (store every Nth line offset).
pub const DEFAULT_INDEX_STRIDE: u64 = 64;

/// Maximum search hits retained for a file or ring scan.
pub const DEFAULT_MAX_SEARCH_HITS: usize = 10_000;

/// Preview bytes stored with each search hit.
pub const DEFAULT_HIT_PREVIEW_BYTES: usize = 240;

/// Maximum JSON payload parsed from a single log line.
pub const DEFAULT_JSON_PREVIEW_BYTES: usize = 64 * 1024;

/// Bytes indexed or searched per `tick` so the TUI stays responsive.
pub const DEFAULT_TICK_BUDGET: usize = 256 * 1024;

/// Bytes read from a growing file or pump per `tick`.
pub const DEFAULT_FOLLOW_BUDGET: usize = 256 * 1024;

/// Runtime limits. Tests construct smaller values; production uses [`LogLimits::default`].
#[derive(Debug, Clone)]
pub struct LogLimits {
    pub max_lines: usize,
    pub max_bytes: usize,
    pub max_line_bytes: usize,
    pub read_chunk: usize,
    pub tail_bytes: u64,
    pub window_bytes: u64,
    pub max_index_entries: usize,
    pub index_stride: u64,
    pub max_search_hits: usize,
    pub hit_preview_bytes: usize,
    pub json_preview_bytes: usize,
    pub tick_budget: usize,
    pub follow_budget: usize,
}

impl Default for LogLimits {
    fn default() -> Self {
        Self {
            max_lines: DEFAULT_MAX_LINES,
            max_bytes: DEFAULT_MAX_BYTES,
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
            read_chunk: DEFAULT_READ_CHUNK,
            tail_bytes: DEFAULT_TAIL_BYTES,
            window_bytes: DEFAULT_WINDOW_BYTES,
            max_index_entries: DEFAULT_MAX_INDEX_ENTRIES,
            index_stride: DEFAULT_INDEX_STRIDE,
            max_search_hits: DEFAULT_MAX_SEARCH_HITS,
            hit_preview_bytes: DEFAULT_HIT_PREVIEW_BYTES,
            json_preview_bytes: DEFAULT_JSON_PREVIEW_BYTES,
            tick_budget: DEFAULT_TICK_BUDGET,
            follow_budget: DEFAULT_FOLLOW_BUDGET,
        }
    }
}

impl LogLimits {
    pub fn for_tests() -> Self {
        Self {
            max_lines: 64,
            max_bytes: 32 * 1024,
            max_line_bytes: 256,
            read_chunk: 128,
            tail_bytes: 512,
            window_bytes: 512,
            max_index_entries: 32,
            index_stride: 4,
            max_search_hits: 32,
            hit_preview_bytes: 80,
            json_preview_bytes: 512,
            tick_budget: 256,
            follow_budget: 256,
        }
    }

    /// Align the ring with core [`Limits`] while keeping logs-specific I/O windows.
    pub fn from_core(limits: &Limits) -> Self {
        let mut out = Self::default();
        out.max_lines = limits.log_ring_lines.max(1);
        out
    }

    pub fn clamp(mut self) -> Self {
        self.max_lines = self.max_lines.clamp(1, 200_000);
        self.max_bytes = self.max_bytes.clamp(1024, 64 * 1024 * 1024);
        self.max_line_bytes = self.max_line_bytes.clamp(32, 1024 * 1024);
        self.read_chunk = self.read_chunk.clamp(32, 1024 * 1024);
        self.tail_bytes = self.tail_bytes.clamp(64, 16 * 1024 * 1024);
        self.window_bytes = self.window_bytes.clamp(64, 16 * 1024 * 1024);
        self.max_index_entries = self.max_index_entries.clamp(8, 65_536);
        self.index_stride = self.index_stride.max(1);
        self.max_search_hits = self.max_search_hits.clamp(1, 100_000);
        self.hit_preview_bytes = self.hit_preview_bytes.clamp(16, 4096);
        self.json_preview_bytes = self.json_preview_bytes.clamp(32, 1024 * 1024);
        self.tick_budget = self.tick_budget.clamp(32, 4 * 1024 * 1024);
        self.follow_budget = self.follow_budget.clamp(32, 4 * 1024 * 1024);
        self
    }
}

/// True when a finished stdin pipe should stay on the historical snapshot path.
pub fn stdin_keeps_snapshot(eof: bool, nbytes: usize, snapshot_limit: usize) -> bool {
    eof && nbytes <= snapshot_limit
}
