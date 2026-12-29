//! Core fallback viewers used until role modules are wired by the integrator:
//! directory listing, hex dump, windowed large files, follow/log ring, simple diff.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::host::StdinPump;
use crate::limits::Limits;
use crate::open::OpenRequest;
use crate::theme::Theme;
use crate::viewers::ViewerAction;

pub struct MessageViewer {
    title: String,
    lines: Vec<String>,
    scroll_y: usize,
}

impl MessageViewer {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        let body = body.into();
        let lines = if body.is_empty() {
            vec![String::new()]
        } else {
            body.lines().map(ToString::to_string).collect()
        };
        Self {
            title: title.into(),
            lines,
            scroll_y: 0,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.scroll_y = (self.scroll_y + 1).min(self.lines.len().saturating_sub(1));
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.scroll_y = self.scroll_y.saturating_sub(1);
            }
            KeyCode::Char('g') => self.scroll_y = 0,
            KeyCode::Char('G') => self.scroll_y = self.lines.len().saturating_sub(1),
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                self.scroll_y = (self.scroll_y + 3).min(self.lines.len().saturating_sub(1));
            }
            MouseEventKind::ScrollUp => {
                self.scroll_y = self.scroll_y.saturating_sub(3);
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let end = (self.scroll_y + area.height as usize).min(self.lines.len());
        let mut out = Vec::new();
        for line in &self.lines[self.scroll_y..end] {
            out.push(Line::from(Span::styled(
                line.clone(),
                Style::default().fg(theme.fg).bg(theme.bg),
            )));
        }
        frame.render_widget(Paragraph::new(out).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        self.title.clone()
    }

    pub fn status_right(&self) -> String {
        format!("{} lines", self.lines.len())
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![("j / k", "Scroll message")]
    }

    pub fn current_line(&self) -> usize {
        self.scroll_y + 1
    }

    pub fn is_capturing_input(&self) -> bool {
        false
    }
}

pub struct DirViewer {
    root: PathBuf,
    entries: Vec<DirEntry>,
    selected: usize,
    scroll_y: usize,
    error: Option<String>,
}

struct DirEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

impl DirViewer {
    pub fn new(root: &Path) -> Self {
        let mut viewer = Self {
            root: root.to_path_buf(),
            entries: Vec::new(),
            selected: 0,
            scroll_y: 0,
            error: None,
        };
        viewer.reload();
        viewer
    }

    pub fn reload(&mut self) {
        self.entries.clear();
        self.error = None;
        let read = match std::fs::read_dir(&self.root) {
            Ok(r) => r,
            Err(err) => {
                self.error = Some(format!("Cannot list {}: {err}", self.root.display()));
                return;
            }
        };
        let mut entries = Vec::new();
        for item in read.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
            entries.push(DirEntry { name, path, is_dir });
        }
        entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        });
        if let Some(parent) = self.root.parent() {
            entries.insert(
                0,
                DirEntry {
                    name: "..".into(),
                    path: parent.to_path_buf(),
                    is_dir: true,
                },
            );
        }
        self.entries = entries;
        self.selected = self.selected.min(self.entries.len().saturating_sub(1));
    }

    fn open_selected(&self) -> ViewerAction {
        let Some(entry) = self.entries.get(self.selected) else {
            return ViewerAction::None;
        };
        if entry.is_dir {
            ViewerAction::Open(OpenRequest::directory(entry.path.clone()))
        } else {
            ViewerAction::Open(OpenRequest::path(entry.path.clone()))
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        let max = self.entries.len().saturating_sub(1);
        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.selected = (self.selected + 1).min(max);
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.selected = self.selected.saturating_sub(1);
            }
            (KeyCode::Enter | KeyCode::Char('l'), _) => return self.open_selected(),
            (KeyCode::Char('g'), KeyModifiers::NONE) => self.selected = 0,
            (KeyCode::Char('G'), _) => self.selected = max,
            (KeyCode::Char('r'), KeyModifiers::NONE) => self.reload(),
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                self.selected = (self.selected + 1).min(self.entries.len().saturating_sub(1));
            }
            MouseEventKind::ScrollUp => {
                self.selected = self.selected.saturating_sub(1);
            }
            MouseEventKind::Down(_) if mouse.row >= area.y && mouse.row < area.y + area.height => {
                let idx = self.scroll_y + (mouse.row - area.y) as usize;
                if idx < self.entries.len() {
                    if self.selected == idx {
                        return self.open_selected();
                    }
                    self.selected = idx;
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if let Some(err) = &self.error {
            frame.render_widget(
                Paragraph::new(err.as_str()).style(Style::default().fg(theme.error).bg(theme.bg)),
                area,
            );
            return;
        }
        let vh = area.height as usize;
        if self.selected < self.scroll_y {
            self.scroll_y = self.selected;
        } else if self.selected >= self.scroll_y + vh {
            self.scroll_y = self.selected + 1 - vh;
        }
        let end = (self.scroll_y + vh).min(self.entries.len());
        let mut lines = Vec::new();
        for (i, entry) in self.entries[self.scroll_y..end].iter().enumerate() {
            let idx = self.scroll_y + i;
            let mark = if entry.is_dir { "/" } else { "" };
            let text = format!(" {}{mark}", entry.name);
            let style = if idx == self.selected {
                theme.selection_style()
            } else if entry.is_dir {
                Style::default().fg(theme.accent).bg(theme.bg)
            } else {
                Style::default().fg(theme.fg).bg(theme.bg)
            };
            lines.push(Line::from(Span::styled(text, style)));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        format!("{}  ({})", self.root.display(), self.entries.len())
    }

    pub fn status_right(&self) -> String {
        "Enter open • nav tree connects later".into()
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k", "Move selection"),
            ("Enter / l", "Open file or directory"),
            ("r", "Reload listing"),
        ]
    }

    pub fn current_line(&self) -> usize {
        self.selected + 1
    }

    pub fn is_capturing_input(&self) -> bool {
        false
    }
}

pub struct HexViewer {
    path: Option<PathBuf>,
    bytes: Vec<u8>,
    file_len: u64,
    offset: u64,
    window: usize,
    scroll_row: usize,
    message: Option<String>,
}

impl HexViewer {
    pub fn from_bytes(bytes: Vec<u8>, message: Option<String>) -> Self {
        let file_len = bytes.len() as u64;
        let window = bytes.len();
        Self {
            path: None,
            bytes,
            file_len,
            offset: 0,
            window,
            scroll_row: 0,
            message,
        }
    }

    pub fn from_file(path: &Path, limits: &Limits) -> Self {
        let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let mut viewer = Self {
            path: Some(path.to_path_buf()),
            bytes: Vec::new(),
            file_len,
            offset: 0,
            window: limits.window_bytes,
            scroll_row: 0,
            message: if file_len > limits.large_file_bytes {
                Some(format!(
                    "large file ({file_len} bytes): windowed hex, not fully loaded"
                ))
            } else {
                None
            },
        };
        viewer.load_window();
        viewer
    }

    fn load_window(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        let mut file = match File::open(path) {
            Ok(f) => f,
            Err(err) => {
                self.message = Some(format!("hex open failed: {err}"));
                self.bytes.clear();
                return;
            }
        };
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut buf = vec![0u8; self.window];
        match file.read(&mut buf) {
            Ok(n) => {
                buf.truncate(n);
                self.bytes = buf;
            }
            Err(err) => {
                self.message = Some(format!("hex read failed: {err}"));
            }
        }
    }

    fn rows(&self) -> usize {
        self.bytes.len().div_ceil(16).max(1)
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        let max = self.rows().saturating_sub(1);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if self.scroll_row < max {
                    self.scroll_row += 1;
                } else if self.path.is_some()
                    && self.offset + (self.bytes.len() as u64) < self.file_len
                {
                    self.offset = self.offset.saturating_add(self.window as u64);
                    self.scroll_row = 0;
                    self.load_window();
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.scroll_row > 0 {
                    self.scroll_row -= 1;
                } else if self.path.is_some() && self.offset > 0 {
                    self.offset = self.offset.saturating_sub(self.window as u64);
                    self.load_window();
                    self.scroll_row = self.rows().saturating_sub(1);
                }
            }
            KeyCode::Char('g') => {
                self.offset = 0;
                self.scroll_row = 0;
                self.load_window();
            }
            KeyCode::Char('G') => {
                if self.path.is_some() && self.file_len > self.window as u64 {
                    self.offset = self.file_len.saturating_sub(self.window as u64);
                    self.load_window();
                }
                self.scroll_row = self.rows().saturating_sub(1);
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                self.scroll_row = (self.scroll_row + 3).min(self.rows().saturating_sub(1));
            }
            MouseEventKind::ScrollUp => {
                self.scroll_row = self.scroll_row.saturating_sub(3);
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let vh = area.height as usize;
        let end = (self.scroll_row + vh).min(self.rows());
        let mut lines = Vec::new();
        if let Some(msg) = &self.message
            && self.scroll_row == 0
        {
            lines.push(Line::from(Span::styled(
                msg.clone(),
                Style::default().fg(theme.warning).bg(theme.bg),
            )));
        }
        for row in self.scroll_row..end {
            let start = row * 16;
            let slice = &self.bytes[start..self.bytes.len().min(start + 16)];
            let mut hex = String::new();
            let mut ascii = String::new();
            for (i, b) in slice.iter().enumerate() {
                if i == 8 {
                    hex.push(' ');
                }
                hex.push_str(&format!("{b:02x} "));
                ascii.push(if b.is_ascii_graphic() || *b == b' ' {
                    *b as char
                } else {
                    '.'
                });
            }
            let addr = self.offset + start as u64;
            let text = format!("{addr:08x}  {hex:<49} |{ascii}|");
            lines.push(Line::from(Span::styled(
                text,
                Style::default().fg(theme.fg).bg(theme.bg),
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        format!("HEX offset {:#x} / {} bytes", self.offset, self.file_len)
    }

    pub fn status_right(&self) -> String {
        "j/k window".into()
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k", "Next / previous hex row or window"),
            ("g / G", "Start / end of file"),
        ]
    }

    pub fn current_line(&self) -> usize {
        self.scroll_row + 1
    }

    pub fn is_capturing_input(&self) -> bool {
        false
    }
}

pub struct WindowTextViewer {
    path: PathBuf,
    file_len: u64,
    offset: u64,
    lines: Vec<String>,
    cursor: usize,
    window: usize,
    message: String,
}

impl WindowTextViewer {
    pub fn open(path: &Path, limits: &Limits) -> Self {
        let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let mut v = Self {
            path: path.to_path_buf(),
            file_len,
            offset: 0,
            lines: Vec::new(),
            cursor: 0,
            window: limits.window_bytes,
            message: format!(
                "File is {file_len} bytes (limit {}). Windowed read, not fully loaded.",
                limits.large_file_bytes
            ),
        };
        v.load_window();
        v
    }

    fn load_window(&mut self) {
        let mut file = match File::open(&self.path) {
            Ok(f) => f,
            Err(err) => {
                self.lines = vec![format!("read failed: {err}")];
                return;
            }
        };
        let _ = file.seek(SeekFrom::Start(self.offset));
        let mut buf = vec![0u8; self.window];
        let n = file.read(&mut buf).unwrap_or(0);
        buf.truncate(n);
        let text = String::from_utf8_lossy(&buf);
        self.lines = text.lines().map(ToString::to_string).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor = self.cursor.min(self.lines.len().saturating_sub(1));
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        let max = self.lines.len().saturating_sub(1);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if self.cursor < max {
                    self.cursor += 1;
                } else if self.offset + (self.window as u64) < self.file_len {
                    self.offset = self.offset.saturating_add((self.window / 2) as u64);
                    self.load_window();
                    self.cursor = 0;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                } else if self.offset > 0 {
                    self.offset = self.offset.saturating_sub((self.window / 2) as u64);
                    self.load_window();
                }
            }
            KeyCode::Char('g') => {
                self.offset = 0;
                self.cursor = 0;
                self.load_window();
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                let _ = self.handle_key(
                    KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                    &Theme::kitty(),
                );
            }
            MouseEventKind::ScrollUp => {
                let _ = self.handle_key(
                    KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
                    &Theme::kitty(),
                );
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let mut lines = vec![Line::from(Span::styled(
            self.message.clone(),
            Style::default()
                .fg(theme.warning)
                .bg(theme.bg)
                .add_modifier(Modifier::BOLD),
        ))];
        let vh = area.height.saturating_sub(1) as usize;
        let start = self.cursor.saturating_sub(vh / 3);
        let end = (start + vh).min(self.lines.len());
        for (i, line) in self.lines[start..end].iter().enumerate() {
            let idx = start + i;
            let style = if idx == self.cursor {
                Style::default().fg(theme.fg).bg(theme.surface_alt)
            } else {
                Style::default().fg(theme.fg).bg(theme.bg)
            };
            lines.push(Line::from(Span::styled(line.clone(), style)));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        format!("window @{:#x} line {}", self.offset, self.cursor + 1)
    }

    pub fn status_right(&self) -> String {
        format!("{} bytes", self.file_len)
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![("j / k", "Move inside the current window")]
    }

    pub fn current_line(&self) -> usize {
        self.cursor + 1
    }

    pub fn is_capturing_input(&self) -> bool {
        false
    }
}

pub struct FollowViewer {
    path: Option<PathBuf>,
    pump: Option<StdinPump>,
    file_pos: u64,
    lines: Vec<String>,
    partial: String,
    ring: usize,
    scroll_y: usize,
    follow: bool,
    errors: usize,
    warns: usize,
}

impl FollowViewer {
    pub fn from_file(path: &Path, limits: &Limits) -> Self {
        let mut v = Self {
            path: Some(path.to_path_buf()),
            pump: None,
            file_pos: 0,
            lines: Vec::new(),
            partial: String::new(),
            ring: limits.log_ring_lines,
            scroll_y: 0,
            follow: true,
            errors: 0,
            warns: 0,
        };
        v.tick();
        v
    }

    pub fn from_pump(pump: StdinPump, limits: &Limits) -> Self {
        let mut v = Self {
            path: None,
            pump: Some(pump),
            file_pos: 0,
            lines: Vec::new(),
            partial: String::new(),
            ring: limits.log_ring_lines,
            scroll_y: 0,
            follow: true,
            errors: 0,
            warns: 0,
        };
        v.tick();
        v
    }

    pub fn tick(&mut self) {
        if let Some(pump) = self.pump.as_mut() {
            pump.poll(64 * 1024);
            if !pump.buf.is_empty() {
                let chunk = String::from_utf8_lossy(&pump.buf).into_owned();
                pump.buf.clear();
                self.push_text(&chunk);
            }
        } else if let Some(path) = &self.path {
            if let Ok(mut file) = File::open(path) {
                let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                if len < self.file_pos {
                    self.file_pos = 0;
                    self.lines.clear();
                }
                if len > self.file_pos {
                    let _ = file.seek(SeekFrom::Start(self.file_pos));
                    let mut buf = vec![0u8; 64 * 1024];
                    if let Ok(n) = file.read(&mut buf) {
                        buf.truncate(n);
                        self.file_pos += n as u64;
                        self.push_text(&String::from_utf8_lossy(&buf));
                    }
                }
            }
        }
        if self.follow {
            self.scroll_y = self.lines.len().saturating_sub(1);
        }
    }

    fn push_text(&mut self, chunk: &str) {
        self.partial.push_str(chunk);
        while let Some(pos) = self.partial.find('\n') {
            let mut line = self.partial[..pos].to_string();
            if line.ends_with('\r') {
                line.pop();
            }
            self.partial = self.partial[pos + 1..].to_string();
            self.count_level(&line);
            self.lines.push(line);
            if self.lines.len() > self.ring {
                let drop = self.lines.len() - self.ring;
                self.lines.drain(..drop);
            }
        }
    }

    fn count_level(&mut self, line: &str) {
        let u = line.to_ascii_uppercase();
        if u.contains("ERROR") || u.contains("FATAL") {
            self.errors += 1;
        } else if u.contains("WARN") {
            self.warns += 1;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        match key.code {
            KeyCode::Char(' ') => {
                self.follow = !self.follow;
                return ViewerAction::Status(if self.follow {
                    "Follow: ON".into()
                } else {
                    "Follow: paused".into()
                });
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.follow = false;
                self.scroll_y = (self.scroll_y + 1).min(self.lines.len().saturating_sub(1));
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.follow = false;
                self.scroll_y = self.scroll_y.saturating_sub(1);
            }
            KeyCode::Char('G') => {
                self.follow = true;
                self.scroll_y = self.lines.len().saturating_sub(1);
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.follow = false;
                self.scroll_y = self.scroll_y.saturating_sub(3);
            }
            MouseEventKind::ScrollDown => {
                self.scroll_y = (self.scroll_y + 3).min(self.lines.len().saturating_sub(1));
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let vh = area.height as usize;
        let start = if self.follow {
            self.lines.len().saturating_sub(vh)
        } else {
            self.scroll_y.min(self.lines.len().saturating_sub(1))
        };
        let end = (start + vh).min(self.lines.len());
        let mut out = Vec::new();
        for line in self.lines.get(start..end).unwrap_or(&[]) {
            let u = line.to_ascii_uppercase();
            let color = if u.contains("ERROR") || u.contains("FATAL") {
                theme.error
            } else if u.contains("WARN") {
                theme.warning
            } else {
                theme.fg
            };
            out.push(Line::from(Span::styled(
                line.clone(),
                Style::default().fg(color).bg(theme.bg),
            )));
        }
        frame.render_widget(Paragraph::new(out).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        format!(
            "LOG {} lines  err {}  warn {}  {}",
            self.lines.len(),
            self.errors,
            self.warns,
            if self.follow { "follow" } else { "paused" }
        )
    }

    pub fn status_right(&self) -> String {
        "Space pause • logs role adds filters".into()
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Space", "Pause / resume auto-follow"),
            ("j / k", "Scroll (pauses follow)"),
            ("G", "Jump to end and resume follow"),
        ]
    }

    pub fn current_line(&self) -> usize {
        self.scroll_y + 1
    }

    pub fn is_capturing_input(&self) -> bool {
        false
    }
}

pub struct DiffViewer {
    left_title: String,
    right_title: String,
    rows: Vec<DiffRow>,
    scroll_y: usize,
}

struct DiffRow {
    left: String,
    right: String,
    changed: bool,
}

impl DiffViewer {
    pub fn from_texts(left_title: &str, left: &str, right_title: &str, right: &str) -> Self {
        let l: Vec<&str> = left.lines().collect();
        let r: Vec<&str> = right.lines().collect();
        let n = l.len().max(r.len());
        let mut rows = Vec::with_capacity(n);
        for i in 0..n {
            let a = l.get(i).copied().unwrap_or("");
            let b = r.get(i).copied().unwrap_or("");
            rows.push(DiffRow {
                left: a.to_string(),
                right: b.to_string(),
                changed: a != b,
            });
        }
        if rows.is_empty() {
            rows.push(DiffRow {
                left: String::new(),
                right: String::new(),
                changed: false,
            });
        }
        Self {
            left_title: left_title.to_string(),
            right_title: right_title.to_string(),
            rows,
            scroll_y: 0,
        }
    }

    pub fn from_paths(old: &Path, new: &Path, limits: &Limits) -> Self {
        let left = read_capped(old, limits);
        let right = read_capped(new, limits);
        Self::from_texts(
            &old.display().to_string(),
            &left,
            &new.display().to_string(),
            &right,
        )
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        let max = self.rows.len().saturating_sub(1);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.scroll_y = (self.scroll_y + 1).min(max);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.scroll_y = self.scroll_y.saturating_sub(1);
            }
            KeyCode::Char('n') => {
                if let Some(i) = self
                    .rows
                    .iter()
                    .enumerate()
                    .skip(self.scroll_y + 1)
                    .find(|(_, r)| r.changed)
                {
                    self.scroll_y = i.0;
                }
            }
            KeyCode::Char('N') => {
                if let Some(i) = self.rows[..self.scroll_y].iter().rposition(|r| r.changed) {
                    self.scroll_y = i;
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                self.scroll_y = (self.scroll_y + 3).min(self.rows.len().saturating_sub(1));
            }
            MouseEventKind::ScrollUp => {
                self.scroll_y = self.scroll_y.saturating_sub(3);
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let half = area.width / 2;
        let vh = area.height as usize;
        let end = (self.scroll_y + vh).min(self.rows.len());
        let mut lines = Vec::new();
        for row in &self.rows[self.scroll_y..end] {
            let style = if row.changed {
                Style::default().fg(theme.warning).bg(theme.bg)
            } else {
                Style::default().fg(theme.fg).bg(theme.bg)
            };
            let left = truncate(&row.left, half.saturating_sub(2) as usize);
            let right = truncate(&row.right, half.saturating_sub(2) as usize);
            lines.push(Line::from(vec![
                Span::styled(format!("{left:<width$}", width = half as usize), style),
                Span::styled(right, style),
            ]));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        format!("{} ↔ {}", self.left_title, self.right_title)
    }

    pub fn status_right(&self) -> String {
        let changed = self.rows.iter().filter(|r| r.changed).count();
        format!("{changed} changed • n/N jump • diff role adds structure")
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k", "Scroll both sides"),
            ("n / N", "Next / previous change"),
        ]
    }

    pub fn current_line(&self) -> usize {
        self.scroll_y + 1
    }

    pub fn is_capturing_input(&self) -> bool {
        false
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max.saturating_sub(1)).collect::<String>() + "…"
    }
}

fn read_capped(path: &Path, limits: &Limits) -> String {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > limits.large_file_bytes => {
            format!(
                "[file too large for fallback diff: {} bytes; diff role should window]",
                meta.len()
            )
        }
        _ => std::fs::read_to_string(path).unwrap_or_else(|e| format!("[read error: {e}]")),
    }
}
