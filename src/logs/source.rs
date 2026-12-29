//! Windowed file I/O, sparse line index and bounded line assembly.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::limits::LogLimits;
use super::parse::{decode_line_bytes, detect_level, strip_ansi};

/// Split a byte stream into bounded lines. Incomplete UTF-8 stays in `partial`.
#[derive(Debug, Clone)]
pub struct LineAssembler {
    partial: Vec<u8>,
    max_line_bytes: usize,
}

impl LineAssembler {
    pub fn new(max_line_bytes: usize) -> Self {
        Self {
            partial: Vec::new(),
            max_line_bytes: max_line_bytes.max(1),
        }
    }

    pub fn push(&mut self, chunk: &[u8], out: &mut Vec<String>) {
        for &b in chunk {
            if b == b'\n' {
                out.push(decode_line_bytes(&self.partial));
                self.partial.clear();
                continue;
            }
            self.partial.push(b);
            if self.partial.len() >= self.max_line_bytes {
                out.push(decode_line_bytes(&self.partial));
                self.partial.clear();
            }
        }
    }

    pub fn finish(&mut self, out: &mut Vec<String>) {
        if !self.partial.is_empty() {
            out.push(decode_line_bytes(&self.partial));
            self.partial.clear();
        }
    }

    pub fn partial_len(&self) -> usize {
        self.partial.len()
    }

    pub fn partial_text(&self) -> Option<String> {
        if self.partial.is_empty() {
            None
        } else {
            Some(decode_line_bytes(&self.partial))
        }
    }
}

/// One line loaded from a file window.
#[derive(Debug, Clone)]
pub struct IndexedLine {
    pub line_no: u64,
    pub offset: u64,
    pub text: String,
}

/// Sparse index plus windowed reads. The whole file is never retained.
#[derive(Debug, Clone)]
pub struct FileIndex {
    path: PathBuf,
    pub file_len: u64,
    offsets: Vec<u64>,
    stride: u64,
    scanned: u64,
    lines_seen: u64,
    complete: bool,
    carry: Vec<u8>,
    errors: u64,
    warns: u64,
    limits: LogLimits,
}

impl FileIndex {
    pub fn open(path: &Path, limits: LogLimits) -> io::Result<Self> {
        let file_len = std::fs::metadata(path)?.len();
        let mut index = Self {
            path: path.to_path_buf(),
            file_len,
            offsets: vec![0],
            stride: limits.index_stride.max(1),
            scanned: 0,
            lines_seen: 0,
            complete: file_len == 0,
            carry: Vec::new(),
            errors: 0,
            warns: 0,
            limits,
        };
        // Small files are indexed immediately so tests and ordinary logs get line numbers.
        if file_len > 0 && file_len <= 4 * 1024 * 1024 {
            while !index.complete {
                index.advance(index.limits.read_chunk.max(index.limits.tick_budget))?;
            }
        }
        Ok(index)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn complete(&self) -> bool {
        self.complete
    }

    pub fn lines_seen(&self) -> u64 {
        self.lines_seen
    }

    pub fn errors(&self) -> u64 {
        self.errors
    }

    pub fn warns(&self) -> u64 {
        self.warns
    }

    pub fn index_bytes(&self) -> usize {
        self.offsets
            .len()
            .saturating_mul(std::mem::size_of::<u64>())
            + self.carry.len()
    }

    pub fn refresh_len(&mut self) -> io::Result<u64> {
        let len = std::fs::metadata(&self.path)?.len();
        if len < self.file_len || len < self.scanned {
            self.reset_scan(len);
        } else {
            self.file_len = len;
            if len > self.scanned {
                self.complete = false;
            }
        }
        Ok(self.file_len)
    }

    fn reset_scan(&mut self, len: u64) {
        self.file_len = len;
        self.offsets.clear();
        self.offsets.push(0);
        self.stride = self.limits.index_stride.max(1);
        self.scanned = 0;
        self.lines_seen = 0;
        self.complete = len == 0;
        self.carry.clear();
        self.errors = 0;
        self.warns = 0;
    }

    /// Scan up to `budget` bytes. Returns true when the current EOF is indexed.
    pub fn advance(&mut self, budget: usize) -> io::Result<bool> {
        if self.complete {
            return Ok(true);
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.scanned))?;
        let mut remaining = budget.max(1);
        let chunk_len = self.limits.read_chunk.max(1);
        let mut buf = vec![0u8; chunk_len];
        let mut cursor = self.scanned;
        while remaining > 0 && cursor < self.file_len {
            let want = remaining
                .min(chunk_len)
                .min((self.file_len - cursor) as usize);
            let n = file.read(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                cursor += 1;
                self.carry.push(b);
                if b == b'\n' || self.carry.len() >= self.limits.max_line_bytes {
                    self.close_carry(cursor);
                }
            }
            remaining = remaining.saturating_sub(n);
        }
        self.scanned = cursor;
        if self.scanned >= self.file_len {
            if !self.carry.is_empty() {
                self.close_carry(self.scanned);
            }
            self.complete = true;
        }
        Ok(self.complete)
    }

    fn close_carry(&mut self, next_offset: u64) {
        let text = decode_line_bytes(&self.carry);
        let level = detect_level(&strip_ansi(&text));
        if level.is_error() {
            self.errors = self.errors.saturating_add(1);
        } else if level.is_warn() {
            self.warns = self.warns.saturating_add(1);
        }
        self.carry.clear();
        self.lines_seen = self.lines_seen.saturating_add(1);
        if self.lines_seen % self.stride == 0 && self.offsets.last().copied() != Some(next_offset) {
            self.offsets.push(next_offset);
            self.compact_index();
        }
    }

    fn compact_index(&mut self) {
        while self.offsets.len() > self.limits.max_index_entries.max(2) {
            self.stride = self.stride.saturating_mul(2).max(1);
            let mut compacted = Vec::with_capacity(self.offsets.len() / 2 + 1);
            for (i, off) in self.offsets.iter().copied().enumerate() {
                if i % 2 == 0 {
                    compacted.push(off);
                }
            }
            if compacted.first().copied() != Some(0) {
                compacted.insert(0, 0);
            }
            self.offsets = compacted;
        }
    }

    /// Read up to `max_lines` starting at 1-based `start_line`.
    pub fn read_lines(
        &self,
        start_line: u64,
        max_lines: usize,
        max_bytes: usize,
    ) -> io::Result<Vec<IndexedLine>> {
        let start_line = start_line.max(1);
        let (base_line, base_off) = self.nearest_index(start_line);
        let mut offset = base_off;
        let mut line_no = base_line;
        if line_no < start_line {
            let (new_off, skipped) = self.skip_lines(offset, start_line - line_no)?;
            offset = new_off;
            line_no += skipped;
        }
        self.read_from(offset, line_no, max_lines, max_bytes)
    }

    fn nearest_index(&self, start_line: u64) -> (u64, u64) {
        if start_line <= 1 || self.offsets.is_empty() {
            return (1, 0);
        }
        let want_idx = ((start_line - 1) / self.stride) as usize;
        let idx = want_idx.min(self.offsets.len().saturating_sub(1));
        let line_no = 1 + (idx as u64) * self.stride;
        (line_no, self.offsets[idx])
    }

    fn skip_lines(&self, mut offset: u64, mut skip: u64) -> io::Result<(u64, u64)> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; self.limits.read_chunk.max(1)];
        let mut skipped = 0u64;
        let mut line_bytes = 0usize;
        while skip > 0 {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                offset += 1;
                line_bytes += 1;
                if b == b'\n' || line_bytes >= self.limits.max_line_bytes {
                    skip -= 1;
                    skipped += 1;
                    line_bytes = 0;
                    if skip == 0 {
                        return Ok((offset, skipped));
                    }
                }
            }
        }
        Ok((offset, skipped))
    }

    fn read_from(
        &self,
        mut offset: u64,
        mut line_no: u64,
        max_lines: usize,
        max_bytes: usize,
    ) -> io::Result<Vec<IndexedLine>> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut out = Vec::new();
        let mut current = Vec::new();
        let mut line_off = offset;
        let mut buf = vec![0u8; self.limits.read_chunk.max(1)];
        let mut read_total = 0usize;
        let cap_bytes = max_bytes.max(1);
        let cap_lines = max_lines.max(1);
        while out.len() < cap_lines && read_total < cap_bytes {
            let n = file.read(&mut buf)?;
            if n == 0 {
                if !current.is_empty() {
                    out.push(IndexedLine {
                        line_no,
                        offset: line_off,
                        text: decode_line_bytes(&current),
                    });
                }
                break;
            }
            for &b in &buf[..n] {
                read_total += 1;
                offset += 1;
                if b == b'\n' {
                    out.push(IndexedLine {
                        line_no,
                        offset: line_off,
                        text: decode_line_bytes(&current),
                    });
                    current.clear();
                    line_no += 1;
                    line_off = offset;
                    if out.len() >= cap_lines {
                        return Ok(out);
                    }
                    continue;
                }
                current.push(b);
                if current.len() >= self.limits.max_line_bytes {
                    out.push(IndexedLine {
                        line_no,
                        offset: line_off,
                        text: decode_line_bytes(&current),
                    });
                    current.clear();
                    line_no += 1;
                    line_off = offset;
                    if out.len() >= cap_lines {
                        return Ok(out);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Read a tail window. Returns the aligned start offset and decoded lines.
    pub fn read_tail(
        &self,
        tail_bytes: u64,
        max_lines: usize,
    ) -> io::Result<(u64, Vec<IndexedLine>)> {
        let start = self.file_len.saturating_sub(tail_bytes);
        let max_bytes = (tail_bytes as usize).saturating_add(self.limits.max_line_bytes);
        self.read_byte_window(start, max_bytes, max_lines)
    }

    /// Read a window starting at `offset`. Returns the aligned start offset.
    pub fn read_byte_window(
        &self,
        offset: u64,
        max_bytes: usize,
        max_lines: usize,
    ) -> io::Result<(u64, Vec<IndexedLine>)> {
        let mut start = offset.min(self.file_len);
        if start > 0 {
            start = self.align_to_line(start)?;
        }
        let mut lines = self.read_from(start, 1, max_lines, max_bytes)?;
        if let Some(first) = self.line_number_at(start) {
            for (i, line) in lines.iter_mut().enumerate() {
                line.line_no = first + i as u64;
            }
        } else {
            for line in &mut lines {
                line.line_no = 0;
            }
        }
        Ok((start, lines))
    }

    fn align_to_line(&self, offset: u64) -> io::Result<u64> {
        if offset == 0 {
            return Ok(0);
        }
        let mut file = File::open(&self.path)?;
        let lookback = offset.min(self.limits.max_line_bytes as u64);
        let from = offset - lookback;
        file.seek(SeekFrom::Start(from))?;
        let mut buf = vec![0u8; lookback as usize];
        let n = file.read(&mut buf)?;
        buf.truncate(n);
        if let Some(pos) = buf.iter().rposition(|&b| b == b'\n') {
            Ok(from + pos as u64 + 1)
        } else {
            Ok(from)
        }
    }

    /// 1-based line number at byte `offset` if the index covers it.
    pub fn line_number_at(&self, offset: u64) -> Option<u64> {
        if offset == 0 {
            return Some(1);
        }
        if !self.complete && offset > self.scanned {
            return None;
        }
        let mut best_idx = 0usize;
        for (i, &off) in self.offsets.iter().enumerate() {
            if off <= offset {
                best_idx = i;
            } else {
                break;
            }
        }
        let base_line = 1 + (best_idx as u64) * self.stride;
        let base_off = self.offsets.get(best_idx).copied().unwrap_or(0);
        if base_off == offset {
            return Some(base_line);
        }
        let skipped = self.count_lines_between(base_off, offset).ok()?;
        Some(base_line + skipped)
    }

    fn count_lines_between(&self, from: u64, target: u64) -> io::Result<u64> {
        if target <= from {
            return Ok(0);
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(from))?;
        let mut left = (target - from) as usize;
        let mut buf = vec![0u8; self.limits.read_chunk.max(1)];
        let mut lines = 0u64;
        let mut line_bytes = 0usize;
        while left > 0 {
            let want = left.min(buf.len());
            let n = file.read(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                line_bytes += 1;
                if b == b'\n' || line_bytes >= self.limits.max_line_bytes {
                    lines += 1;
                    line_bytes = 0;
                }
            }
            left -= n;
        }
        Ok(lines)
    }

    pub fn line_count(&self) -> Option<u64> {
        if !self.complete {
            return None;
        }
        if self.file_len == 0 {
            Some(0)
        } else {
            Some(self.lines_seen.max(1))
        }
    }

    /// Read newly appended bytes from `pos`, capped by `budget`.
    pub fn read_from_pos(&self, pos: u64, budget: usize) -> io::Result<(u64, Vec<u8>)> {
        let len = std::fs::metadata(&self.path)?.len();
        if pos >= len {
            return Ok((pos, Vec::new()));
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(pos))?;
        let want = budget.min((len - pos) as usize).max(1);
        let mut buf = vec![0u8; want];
        let n = file.read(&mut buf)?;
        buf.truncate(n);
        Ok((pos + n as u64, buf))
    }
}
