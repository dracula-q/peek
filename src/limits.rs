//! Resource limits for peek. Ordinary file open stays on the fast path;
//! heavy modes consult these caps before reading or decoding.

/// Default snapshot size for stdin and in-memory open (16 MiB).
pub const DEFAULT_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

/// Files larger than this are opened in a windowed/hex/log mode.
pub const DEFAULT_LARGE_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Maximum decompressed payload a role may materialize (64 MiB).
pub const DEFAULT_MAX_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum archive members a listing may keep.
pub const DEFAULT_MAX_ARCHIVE_ENTRIES: usize = 10_000;

/// Ring buffer of log/follow lines kept in memory.
pub const DEFAULT_LOG_RING_LINES: usize = 5_000;

/// Bytes read per window for large-file / hex viewers.
pub const DEFAULT_WINDOW_BYTES: usize = 64 * 1024;

/// How long to wait for a piped stdin EOF before treating the stream as live.
pub const STDIN_SNAPSHOT_WAIT_MS: u64 = 120;

/// Maximum clipboard payload accepted by `peek --clipboard`.
pub const DEFAULT_CLIPBOARD_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub snapshot_bytes: usize,
    pub large_file_bytes: u64,
    pub max_decompressed_bytes: u64,
    pub max_archive_entries: usize,
    pub log_ring_lines: usize,
    pub window_bytes: usize,
    pub clipboard_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            snapshot_bytes: DEFAULT_SNAPSHOT_BYTES,
            large_file_bytes: DEFAULT_LARGE_FILE_BYTES,
            max_decompressed_bytes: DEFAULT_MAX_DECOMPRESSED_BYTES,
            max_archive_entries: DEFAULT_MAX_ARCHIVE_ENTRIES,
            log_ring_lines: DEFAULT_LOG_RING_LINES,
            window_bytes: DEFAULT_WINDOW_BYTES,
            clipboard_bytes: DEFAULT_CLIPBOARD_BYTES,
        }
    }
}

impl Limits {
    pub fn clamp(mut self) -> Self {
        self.snapshot_bytes = self.snapshot_bytes.clamp(1024, 32 * 1024 * 1024);
        self.large_file_bytes = self.large_file_bytes.clamp(1024, 64 * 1024 * 1024);
        self.max_decompressed_bytes = self.max_decompressed_bytes.clamp(1024, 256 * 1024 * 1024);
        self.max_archive_entries = self.max_archive_entries.clamp(1, 100_000);
        self.log_ring_lines = self.log_ring_lines.clamp(100, 50_000);
        self.window_bytes = self.window_bytes.clamp(4096, 1024 * 1024);
        self.clipboard_bytes = self.clipboard_bytes.clamp(1024, 32 * 1024 * 1024);
        self
    }
}
