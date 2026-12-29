//! Bounded ring of parsed log lines.

use std::collections::VecDeque;

use super::limits::LogLimits;
use super::parse::{ParsedLine, parse_log_line};

/// One retained line plus counters used by the viewer.
#[derive(Debug, Clone)]
pub struct LogLine {
    pub parsed: ParsedLine,
    /// 1-based sequence among ingested lines (not reset on eviction).
    pub seq: u64,
    /// Byte offset in the source file when known.
    pub file_offset: Option<u64>,
}

impl LogLine {
    pub fn from_raw(raw: String, seq: u64, file_offset: Option<u64>) -> Self {
        Self {
            parsed: parse_log_line(&raw),
            seq,
            file_offset,
        }
    }

    pub fn payload_bytes(&self) -> usize {
        self.parsed.raw.len()
    }
}

/// In-memory ring. Evicts from the front when line or byte caps are exceeded.
#[derive(Debug, Clone)]
pub struct LogRing {
    lines: VecDeque<LogLine>,
    bytes: usize,
    max_lines: usize,
    max_bytes: usize,
    next_seq: u64,
    dropped: u64,
    seen: u64,
    errors: u64,
    warns: u64,
}

impl LogRing {
    pub fn new(limits: &LogLimits) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            max_lines: limits.max_lines.max(1),
            max_bytes: limits.max_bytes.max(1),
            next_seq: 1,
            dropped: 0,
            seen: 0,
            errors: 0,
            warns: 0,
        }
    }

    pub fn push_raw(&mut self, raw: String, file_offset: Option<u64>) {
        let line = LogLine::from_raw(raw, self.next_seq, file_offset);
        self.next_seq = self.next_seq.saturating_add(1);
        self.seen = self.seen.saturating_add(1);
        if line.parsed.level.is_error() {
            self.errors = self.errors.saturating_add(1);
        } else if line.parsed.level.is_warn() {
            self.warns = self.warns.saturating_add(1);
        }
        self.bytes = self.bytes.saturating_add(line.payload_bytes());
        self.lines.push_back(line);
        self.evict();
    }

    fn evict(&mut self) {
        while self.lines.len() > self.max_lines || self.bytes > self.max_bytes {
            let Some(front) = self.lines.pop_front() else {
                self.bytes = 0;
                break;
            };
            self.bytes = self.bytes.saturating_sub(front.payload_bytes());
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.bytes = 0;
    }

    /// Remove the newest retained line without changing lifetime counters.
    pub fn pop_back(&mut self) -> Option<LogLine> {
        let line = self.lines.pop_back()?;
        self.bytes = self.bytes.saturating_sub(line.payload_bytes());
        Some(line)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn payload_bytes(&self) -> usize {
        self.bytes
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn seen(&self) -> u64 {
        self.seen
    }

    pub fn errors(&self) -> u64 {
        self.errors
    }

    pub fn warns(&self) -> u64 {
        self.warns
    }

    pub fn get(&self, idx: usize) -> Option<&LogLine> {
        self.lines.get(idx)
    }

    pub fn iter(&self) -> impl Iterator<Item = &LogLine> {
        self.lines.iter()
    }

    pub fn lines(&self) -> &VecDeque<LogLine> {
        &self.lines
    }
}
