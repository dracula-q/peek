//! Hex + ASCII viewer with windowed reads for large binaries.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::theme::Theme;
use crate::viewers::ViewerAction;

use super::super::hex::{
    file_len, format_hex_line, parse_search_needle, read_window, search_file, window_start_for,
};
use super::super::limits::{HEX_LINE_BYTES, HEX_WINDOW_BYTES};

pub struct HexViewer {
    path: Option<PathBuf>,
    memory: Option<Vec<u8>>,
    file_len: u64,
    window_start: u64,
    window: Vec<u8>,
    cursor: u64,
    scroll_line: u64,
    last_height: usize,
    search_mode: bool,
    search_query: String,
    error: Option<String>,
}

impl HexViewer {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let file_len = bytes.len() as u64;
        Self {
            path: None,
            memory: Some(bytes.clone()),
            file_len,
            window_start: 0,
            window: bytes,
            cursor: 0,
            scroll_line: 0,
            last_height: 20,
            search_mode: false,
            search_query: String::new(),
            error: None,
        }
    }

    pub fn from_path(path: PathBuf) -> Self {
        let mut viewer = Self {
            path: Some(path.clone()),
            memory: None,
            file_len: 0,
            window_start: 0,
            window: Vec::new(),
            cursor: 0,
            scroll_line: 0,
            last_height: 20,
            search_mode: false,
            search_query: String::new(),
            error: None,
        };
        match file_len(&path) {
            Ok(len) => {
                viewer.file_len = len;
                viewer.reload_window();
            }
            Err(err) => viewer.error = Some(err),
        }
        viewer
    }

    fn reload_window(&mut self) {
        if let Some(mem) = &self.memory {
            self.window_start = 0;
            self.window = mem.clone();
            return;
        }
        let Some(path) = &self.path else {
            return;
        };
        self.window_start = window_start_for(self.cursor, self.file_len);
        match read_window(path, self.window_start, HEX_WINDOW_BYTES) {
            Ok(buf) => {
                self.window = buf;
                self.error = None;
            }
            Err(err) => self.error = Some(err),
        }
    }

    fn ensure_cursor_loaded(&mut self) {
        if self.memory.is_some() {
            return;
        }
        let end = self.window_start + self.window.len() as u64;
        if self.cursor < self.window_start || self.cursor >= end {
            self.reload_window();
        }
    }

    fn line_count(&self) -> u64 {
        self.file_len.div_ceil(HEX_LINE_BYTES as u64).max(1)
    }

    fn cursor_line(&self) -> u64 {
        self.cursor / HEX_LINE_BYTES as u64
    }

    fn ensure_visible(&mut self) {
        let line = self.cursor_line();
        let vh = self.last_height.max(1) as u64;
        if line < self.scroll_line {
            self.scroll_line = line;
        } else if line >= self.scroll_line + vh {
            self.scroll_line = line + 1 - vh;
        }
    }

    fn byte_at(&self, offset: u64) -> Option<u8> {
        if offset >= self.file_len {
            return None;
        }
        if let Some(mem) = &self.memory {
            return mem.get(offset as usize).copied();
        }
        let rel = offset.checked_sub(self.window_start)? as usize;
        self.window.get(rel).copied()
    }

    pub fn is_capturing_input(&self) -> bool {
        self.search_mode
    }

    pub fn current_line(&self) -> usize {
        (self.cursor_line() + 1) as usize
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        let line = (line_1based.saturating_sub(1) as u64).min(self.line_count().saturating_sub(1));
        self.cursor = (line * HEX_LINE_BYTES as u64).min(self.file_len.saturating_sub(1));
        self.ensure_cursor_loaded();
        self.ensure_visible();
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if self.search_mode {
            match key.code {
                KeyCode::Esc => self.search_mode = false,
                KeyCode::Enter => {
                    self.search_mode = false;
                    return self.run_search();
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                }
                KeyCode::Char(c) => self.search_query.push(c),
                _ => {}
            }
            return ViewerAction::None;
        }

        let max_off = self.file_len.saturating_sub(1);
        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.cursor = (self.cursor + HEX_LINE_BYTES as u64).min(max_off);
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.cursor = self.cursor.saturating_sub(HEX_LINE_BYTES as u64);
            }
            (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE) => {
                self.cursor = (self.cursor + 1).min(max_off);
            }
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                self.cursor = self.cursor.saturating_sub(1);
            }
            (KeyCode::Char('g') | KeyCode::Home, KeyModifiers::NONE) => {
                self.cursor = 0;
                self.scroll_line = 0;
            }
            (KeyCode::Char('G') | KeyCode::End, _) => {
                self.cursor = max_off;
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) | (KeyCode::PageDown, _) => {
                let step = (self.last_height as u64 / 2).max(1) * HEX_LINE_BYTES as u64;
                self.cursor = (self.cursor + step).min(max_off);
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) | (KeyCode::PageUp, _) => {
                let step = (self.last_height as u64 / 2).max(1) * HEX_LINE_BYTES as u64;
                self.cursor = self.cursor.saturating_sub(step);
            }
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                self.search_mode = true;
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                return self.run_search_from(self.cursor.saturating_add(1));
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                let line_off = self.cursor_line() * HEX_LINE_BYTES as u64;
                let mut chunk = Vec::new();
                for i in 0..HEX_LINE_BYTES as u64 {
                    if let Some(b) = self.byte_at(line_off + i) {
                        chunk.push(b);
                    }
                }
                return ViewerAction::Copy {
                    label: format!("hex {:08X}", line_off),
                    text: format_hex_line(line_off, &chunk),
                };
            }
            _ => {}
        }
        self.ensure_cursor_loaded();
        self.ensure_visible();
        ViewerAction::None
    }

    fn run_search(&mut self) -> ViewerAction {
        self.run_search_from(0)
    }

    fn run_search_from(&mut self, from: u64) -> ViewerAction {
        let needle = parse_search_needle(&self.search_query);
        if needle.is_empty() {
            return ViewerAction::None;
        }
        if let Some(mem) = &self.memory {
            let start = from as usize;
            if start < mem.len()
                && let Some(i) = mem[start..]
                    .windows(needle.len())
                    .position(|w| w == needle.as_slice())
            {
                self.cursor = (start + i) as u64;
                self.ensure_visible();
                return ViewerAction::Status(format!("match at {:08X}", self.cursor));
            }
            return ViewerAction::Status("no hex/ascii match".into());
        }
        let Some(path) = self.path.clone() else {
            return ViewerAction::None;
        };
        match search_file(&path, &needle, from) {
            Ok(Some(off)) => {
                self.cursor = off;
                self.ensure_cursor_loaded();
                self.ensure_visible();
                ViewerAction::Status(format!("match at {off:08X}"))
            }
            Ok(None) => ViewerAction::Status("no hex/ascii match".into()),
            Err(err) => ViewerAction::Status(err),
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        let max_off = self.file_len.saturating_sub(1);
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                self.cursor = (self.cursor + 3 * HEX_LINE_BYTES as u64).min(max_off);
            }
            MouseEventKind::ScrollUp => {
                self.cursor = self.cursor.saturating_sub(3 * HEX_LINE_BYTES as u64);
            }
            _ => {}
        }
        self.ensure_cursor_loaded();
        self.ensure_visible();
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        self.last_height = area.height as usize;
        if let Some(err) = &self.error {
            frame.render_widget(
                Paragraph::new(err.as_str()).style(Style::default().fg(theme.error).bg(theme.bg)),
                area,
            );
            return;
        }
        self.ensure_cursor_loaded();
        let mut lines = Vec::new();
        let vh = area.height as u64;
        for i in 0..vh {
            let line = self.scroll_line + i;
            let offset = line * HEX_LINE_BYTES as u64;
            if offset >= self.file_len && self.file_len > 0 {
                break;
            }
            let mut chunk = Vec::new();
            for b in 0..HEX_LINE_BYTES as u64 {
                if let Some(v) = self.byte_at(offset + b) {
                    chunk.push(v);
                }
            }
            if chunk.is_empty() && self.file_len > 0 {
                // Window miss: reload around this line.
                self.cursor = offset.min(self.file_len.saturating_sub(1));
                self.ensure_cursor_loaded();
                for b in 0..HEX_LINE_BYTES as u64 {
                    if let Some(v) = self.byte_at(offset + b) {
                        chunk.push(v);
                    }
                }
            }
            let text = format_hex_line(offset, &chunk);
            let sel = line == self.cursor_line();
            lines.push(Line::from(Span::styled(
                text,
                Style::default()
                    .fg(if sel { theme.selection_fg } else { theme.fg })
                    .bg(if sel { theme.selection_bg } else { theme.bg }),
            )));
        }
        if self.search_mode {
            lines.push(Line::from(Span::styled(
                format!(" /{}█", self.search_query),
                Style::default().fg(theme.accent).bg(theme.surface),
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        format!("HEX • {} bytes • offset {:08X}", self.file_len, self.cursor)
    }

    pub fn status_right(&self) -> String {
        format!("line {}/{}", self.cursor_line() + 1, self.line_count())
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("h/j/k/l", "Move by byte / line"),
            ("g / G", "Start / end of file"),
            ("/", "Search ASCII or hex (0x...)"),
            ("n", "Next match"),
            ("y", "Copy current hex line"),
        ]
    }
}
