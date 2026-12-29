//! Interactive log viewer: follow ring, whole-file browse, filters and search.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthChar;

use crate::host::StdinPump;
use crate::limits::Limits;
use crate::theme::Theme;
use crate::viewers::ViewerAction;

use super::filter::LevelFilter;
use super::fold::{FoldedRow, fold_repeats};
use super::level::LogLevel;
use super::limits::LogLimits;
use super::parse::pretty_json;
use super::ring::{LogLine, LogRing};
use super::search::{FileSearch, Matcher, SearchHit, search_ring};
use super::source::{FileIndex, IndexedLine, LineAssembler};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Follow,
    Browse,
}

enum Source {
    Memory,
    File { path: PathBuf, pos: u64 },
    Pump(StdinPump),
}

/// Full log viewer used for `--log`, `--follow` and live stdin.
pub struct LogViewer {
    title: String,
    limits: LogLimits,
    ring: LogRing,
    assembler: LineAssembler,
    source: Source,
    index: Option<FileIndex>,
    mode: Mode,
    follow: bool,
    cursor: usize,
    scroll_x: usize,
    filter: LevelFilter,
    fold: bool,
    search_mode: bool,
    search_query: String,
    matcher: Option<Matcher>,
    ring_hits: Vec<usize>,
    file_hits: Vec<SearchHit>,
    file_search: Option<FileSearch>,
    hit_cursor: usize,
    json_panel: Option<Vec<String>>,
    message: Option<String>,
    browse_start: u64,
    browse_lines: Vec<IndexedLine>,
    browse_cursor: usize,
    last_height: usize,
    eof: bool,
}

impl LogViewer {
    pub fn from_file(path: &Path, limits: &Limits) -> Self {
        Self::open_path(path, LogLimits::from_core(limits), Mode::Follow, true)
    }

    pub fn from_follow_file(path: &Path, limits: &Limits) -> Self {
        Self::from_file(path, limits)
    }

    pub fn from_log_file(path: &Path, limits: &Limits) -> Self {
        Self::open_path(path, LogLimits::from_core(limits), Mode::Browse, true)
    }

    pub fn from_pump(pump: StdinPump, limits: &Limits) -> Self {
        Self::from_stdin_follow(pump, limits)
    }

    pub fn from_stdin_follow(pump: StdinPump, limits: &Limits) -> Self {
        let log_limits = LogLimits::from_core(limits);
        let mut viewer = Self::blank(
            "<stdin>",
            log_limits,
            Source::Pump(pump),
            Mode::Follow,
            true,
        );
        viewer.tick();
        viewer
    }

    pub fn from_bytes(title: &str, bytes: &[u8], limits: &Limits) -> Self {
        let log_limits = LogLimits::from_core(limits);
        let mut viewer = Self::blank(title, log_limits, Source::Memory, Mode::Follow, false);
        viewer.ingest_bytes(bytes);
        viewer.ingest_eof();
        viewer.follow = false;
        viewer.cursor = 0;
        viewer
    }

    pub fn with_limits(title: &str, limits: LogLimits) -> Self {
        Self::blank(title, limits.clamp(), Source::Memory, Mode::Follow, false)
    }

    pub fn open_path_with_limits(path: &Path, limits: LogLimits, browse: bool) -> Self {
        Self::open_path(
            path,
            limits.clamp(),
            if browse { Mode::Browse } else { Mode::Follow },
            true,
        )
    }

    fn blank(title: &str, limits: LogLimits, source: Source, mode: Mode, follow: bool) -> Self {
        Self {
            title: title.to_string(),
            ring: LogRing::new(&limits),
            assembler: LineAssembler::new(limits.max_line_bytes),
            limits,
            source,
            index: None,
            mode,
            follow,
            cursor: 0,
            scroll_x: 0,
            filter: LevelFilter::default(),
            fold: true,
            search_mode: false,
            search_query: String::new(),
            matcher: None,
            ring_hits: Vec::new(),
            file_hits: Vec::new(),
            file_search: None,
            hit_cursor: 0,
            json_panel: None,
            message: None,
            browse_start: 1,
            browse_lines: Vec::new(),
            browse_cursor: 0,
            last_height: 24,
            eof: false,
        }
    }

    fn open_path(path: &Path, limits: LogLimits, mode: Mode, follow: bool) -> Self {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("log")
            .to_string();
        let mut viewer = Self::blank(
            &title,
            limits.clone(),
            Source::File {
                path: path.to_path_buf(),
                pos: 0,
            },
            mode,
            follow,
        );
        match FileIndex::open(path, limits.clone()) {
            Ok(index) => {
                viewer.index = Some(index);
                viewer.load_initial_file();
            }
            Err(err) => {
                viewer.message = Some(format!("cannot open {}: {err}", path.display()));
            }
        }
        viewer
    }

    fn load_initial_file(&mut self) {
        let Some(index) = self.index.as_ref() else {
            return;
        };
        match index.read_tail(self.limits.tail_bytes, self.limits.max_lines) {
            Ok((_start, lines)) => {
                for line in &lines {
                    self.ring.push_raw(line.text.clone(), Some(line.offset));
                }
            }
            Err(err) => {
                self.message = Some(format!("tail read failed: {err}"));
            }
        }
        if let Source::File { pos, .. } = &mut self.source {
            *pos = self.index.as_ref().map(|i| i.file_len).unwrap_or(0);
        }
        self.seed_unterminated_tail();
        if self.mode == Mode::Browse {
            self.seek_browse_end();
        } else if self.follow {
            self.cursor = self.visible_rows().len().saturating_sub(1);
        }
    }

    /// If the file does not end with a newline, keep the last fragment in the
    /// assembler so a later append continues the same line.
    fn seed_unterminated_tail(&mut self) {
        let Source::File { path, pos } = &self.source else {
            return;
        };
        if *pos == 0 {
            return;
        }
        let path = path.clone();
        let pos = *pos;
        let Ok(mut file) = std::fs::File::open(&path) else {
            return;
        };
        use std::io::{Read, Seek, SeekFrom};
        if file.seek(SeekFrom::Start(pos - 1)).is_err() {
            return;
        }
        let mut last = [0u8; 1];
        if file.read(&mut last).ok() != Some(1) || last[0] == b'\n' {
            return;
        }
        if let Some(line) = self.ring.pop_back() {
            self.assembler = LineAssembler::new(self.limits.max_line_bytes);
            let mut ignored = Vec::new();
            self.assembler
                .push(line.parsed.raw.as_bytes(), &mut ignored);
        }
    }

    pub fn ingest_bytes(&mut self, bytes: &[u8]) {
        let mut lines = Vec::new();
        self.assembler.push(bytes, &mut lines);
        for line in lines {
            self.ring.push_raw(line, None);
        }
        if self.follow && self.mode == Mode::Follow {
            self.cursor = self.visible_rows().len().saturating_sub(1);
        }
    }

    pub fn ingest_eof(&mut self) {
        let mut lines = Vec::new();
        self.assembler.finish(&mut lines);
        for line in lines {
            self.ring.push_raw(line, None);
        }
        self.eof = true;
    }

    pub fn retained_lines(&self) -> usize {
        self.ring.len()
    }

    pub fn retained_payload_bytes(&self) -> usize {
        let browse = self
            .browse_lines
            .iter()
            .map(|l| l.text.len())
            .sum::<usize>();
        let hits = self
            .file_hits
            .iter()
            .map(|h| h.preview.len())
            .sum::<usize>();
        let index = self.index.as_ref().map(FileIndex::index_bytes).unwrap_or(0);
        self.ring.payload_bytes() + browse + hits + index
    }

    pub fn error_count(&self) -> u64 {
        if let Some(index) = &self.index
            && index.complete()
        {
            index.errors()
        } else {
            self.ring.errors()
        }
    }

    pub fn warn_count(&self) -> u64 {
        if let Some(index) = &self.index
            && index.complete()
        {
            index.warns()
        } else {
            self.ring.warns()
        }
    }

    pub fn tick(&mut self) {
        self.poll_source();
        if let Some(index) = self.index.as_mut() {
            let _ = index.refresh_len();
            let _ = index.advance(self.limits.tick_budget);
        }
        if let Some(search) = self.file_search.as_mut() {
            let _ = search.advance(self.limits.tick_budget);
            if search.done {
                self.file_hits = search.hits.clone();
                self.file_search = None;
                if self.file_hits.is_empty() {
                    self.message = Some("no matches".into());
                } else {
                    self.message = Some(format!("{} matches", self.file_hits.len()));
                    self.hit_cursor = 0;
                    self.jump_hit(0);
                }
            }
        }
        if self.mode == Mode::Browse && self.follow {
            self.seek_browse_end();
        }
        if self.follow && self.mode == Mode::Follow {
            self.cursor = self.visible_rows().len().saturating_sub(1);
        }
    }

    fn poll_source(&mut self) {
        enum Poll {
            Idle,
            Pump { chunk: Vec<u8>, eof: bool },
            File { path: PathBuf, pos: u64, len: u64 },
        }
        let action = match &mut self.source {
            Source::Memory => Poll::Idle,
            Source::Pump(pump) => {
                pump.poll(1024 * 1024);
                Poll::Pump {
                    chunk: std::mem::take(&mut pump.buf),
                    eof: pump.eof,
                }
            }
            Source::File { path, pos } => {
                let len = std::fs::metadata(&*path).map(|m| m.len()).unwrap_or(0);
                Poll::File {
                    path: path.clone(),
                    pos: *pos,
                    len,
                }
            }
        };
        match action {
            Poll::Idle => {}
            Poll::Pump { chunk, eof } => {
                if !chunk.is_empty() {
                    self.ingest_bytes(&chunk);
                }
                if eof {
                    self.ingest_eof();
                }
            }
            Poll::File { path, pos, len } => {
                if len < pos {
                    self.ring.clear();
                    self.assembler = LineAssembler::new(self.limits.max_line_bytes);
                    if let Source::File { pos, .. } = &mut self.source {
                        *pos = 0;
                    }
                    if let Ok(index) = FileIndex::open(&path, self.limits.clone()) {
                        self.index = Some(index);
                    }
                    self.load_initial_file();
                    return;
                }
                if len > pos {
                    let budget = self.limits.follow_budget;
                    let read = self
                        .index
                        .as_ref()
                        .map(|index| index.read_from_pos(pos, budget));
                    match read {
                        Some(Ok((new_pos, bytes))) => {
                            if let Source::File { pos, .. } = &mut self.source {
                                *pos = new_pos;
                            }
                            self.ingest_bytes(&bytes);
                        }
                        Some(Err(err)) => {
                            self.message = Some(format!("follow read failed: {err}"));
                        }
                        None => {}
                    }
                }
            }
        }
    }

    pub fn reload(&mut self) {
        if let Source::File { path, .. } = &self.source {
            let path = path.clone();
            let browse = self.mode == Mode::Browse;
            *self = Self::open_path(
                &path,
                self.limits.clone(),
                if browse { Mode::Browse } else { Mode::Follow },
                true,
            );
        }
    }

    pub fn shutdown(&mut self) {
        self.file_search = None;
        self.json_panel = None;
        self.browse_lines.clear();
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        let line = line_1based.max(1) as u64;
        if self.index.is_some() {
            self.mode = Mode::Browse;
            self.follow = false;
            self.browse_start = line;
            self.reload_browse_window();
            self.browse_cursor = 0;
            return;
        }
        let rows = self.visible_rows();
        if rows.is_empty() {
            self.cursor = 0;
            return;
        }
        self.follow = false;
        self.cursor = (line_1based.saturating_sub(1)).min(rows.len() - 1);
    }

    pub fn goto_anchor(&mut self, name: &str) {
        if let Ok(line) = name.parse::<usize>() {
            self.goto_line(line);
        }
    }

    pub fn current_line(&self) -> usize {
        if self.mode == Mode::Browse {
            self.browse_lines
                .get(self.browse_cursor)
                .map(|l| l.line_no.max(1) as usize)
                .unwrap_or(self.browse_start as usize)
        } else {
            self.cursor + 1
        }
    }

    pub fn is_capturing_input(&self) -> bool {
        self.search_mode
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if self.search_mode {
            return self.handle_search_key(key);
        }
        if self.json_panel.is_some() && matches!(key.code, KeyCode::Esc | KeyCode::Char('J')) {
            self.json_panel = None;
            return ViewerAction::None;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Char(' '), _) => {
                self.follow = !self.follow;
                if self.follow {
                    self.jump_end();
                }
                ViewerAction::Status(if self.follow {
                    "Follow: ON".into()
                } else {
                    "Follow: paused".into()
                })
            }
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.move_cursor(1);
                ViewerAction::None
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.move_cursor(-1);
                ViewerAction::None
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) => {
                self.move_cursor(self.last_height as isize);
                ViewerAction::None
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.move_cursor(-(self.last_height as isize));
                ViewerAction::None
            }
            (KeyCode::Char('g'), KeyModifiers::NONE) => {
                self.follow = false;
                self.jump_start();
                ViewerAction::None
            }
            (KeyCode::Char('G'), _) => {
                self.follow = true;
                self.jump_end();
                ViewerAction::None
            }
            (KeyCode::Char('b'), KeyModifiers::NONE) => {
                self.toggle_browse();
                ViewerAction::Status(match self.mode {
                    Mode::Browse => "Browse: whole file".into(),
                    Mode::Follow => "Follow ring".into(),
                })
            }
            (KeyCode::Char('F'), _) => {
                self.filter.cycle_min();
                self.clamp_cursor();
                ViewerAction::Status(format!("level ≥ {}", self.filter.label()))
            }
            (KeyCode::Char('0'), KeyModifiers::NONE) => {
                self.filter.clear();
                ViewerAction::Status("level filter cleared".into())
            }
            (KeyCode::Char('z'), KeyModifiers::NONE) => {
                self.fold = !self.fold;
                self.clamp_cursor();
                ViewerAction::Status(if self.fold {
                    "fold repeats: on".into()
                } else {
                    "fold repeats: off".into()
                })
            }
            (KeyCode::Char('J'), _) => {
                self.toggle_json();
                ViewerAction::None
            }
            (KeyCode::Char('/'), _) => {
                self.search_mode = true;
                self.search_query.clear();
                ViewerAction::None
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                self.jump_hit(1);
                ViewerAction::None
            }
            (KeyCode::Char('N'), _) => {
                self.jump_hit(-1);
                ViewerAction::None
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => self.copy_current(),
            (KeyCode::Char('h') | KeyCode::Left, _) => {
                self.scroll_x = self.scroll_x.saturating_sub(4);
                ViewerAction::None
            }
            (KeyCode::Char('l') | KeyCode::Right, _) => {
                self.scroll_x = self.scroll_x.saturating_add(4);
                ViewerAction::None
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                self.reload();
                ViewerAction::Status("reloaded".into())
            }
            (KeyCode::Esc, _) => {
                self.json_panel = None;
                self.matcher = None;
                self.ring_hits.clear();
                self.file_hits.clear();
                ViewerAction::None
            }
            _ => ViewerAction::None,
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> ViewerAction {
        match key.code {
            KeyCode::Esc => {
                self.search_mode = false;
                ViewerAction::None
            }
            KeyCode::Enter => {
                self.search_mode = false;
                self.run_search();
                ViewerAction::Status(format!("search: {}", self.search_query))
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                ViewerAction::None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.search_query.push(c);
                ViewerAction::None
            }
            _ => ViewerAction::None,
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.move_cursor(-3);
            }
            MouseEventKind::ScrollDown => {
                self.move_cursor(3);
            }
            MouseEventKind::Down(_) if mouse.row >= area.y && mouse.row < area.y + area.height => {
                let row = (mouse.row - area.y) as usize;
                if self.mode == Mode::Browse {
                    if row < self.browse_lines.len() {
                        self.browse_cursor = row;
                        self.follow = false;
                    }
                } else {
                    let start = self.follow_view_start();
                    let idx = start + row;
                    if idx < self.visible_rows().len() {
                        self.cursor = idx;
                        self.follow = false;
                    }
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        self.last_height = area.height.max(1) as usize;
        if self.search_mode {
            self.last_height = self.last_height.saturating_sub(1).max(1);
        }
        let mut lines = Vec::new();
        if let Some(msg) = &self.message
            && self.mode == Mode::Follow
            && self.ring.is_empty()
        {
            lines.push(Line::from(Span::styled(
                msg.clone(),
                Style::default().fg(theme.warning).bg(theme.bg),
            )));
        }
        if self.mode == Mode::Browse {
            self.ensure_browse_window();
            let rows = self.browse_visible();
            let vh = self.last_height;
            if !rows.is_empty() {
                self.browse_cursor = self.browse_cursor.min(rows.len() - 1);
            } else {
                self.browse_cursor = 0;
            }
            let start = self.browse_cursor.saturating_sub(vh.saturating_sub(1));
            let end = (start + vh).min(rows.len());
            for (i, row) in rows.get(start..end).unwrap_or(&[]).iter().enumerate() {
                let selected = start + i == self.browse_cursor;
                lines.push(self.paint_row(row, selected, area.width, theme));
            }
        } else {
            let rows = self.visible_rows();
            let vh = self.last_height;
            let start = if self.follow {
                rows.len().saturating_sub(vh)
            } else {
                self.cursor
                    .saturating_sub(vh.saturating_sub(1))
                    .min(rows.len().saturating_sub(1))
            };
            let end = (start + vh).min(rows.len());
            if !self.follow {
                self.cursor = self.cursor.min(rows.len().saturating_sub(1));
            }
            for (i, row) in rows.get(start..end).unwrap_or(&[]).iter().enumerate() {
                let selected = !self.follow && start + i == self.cursor;
                lines.push(self.paint_row(row, selected, area.width, theme));
            }
            if let Some(partial) = self.assembler.partial_text() {
                lines.push(Line::from(Span::styled(
                    clip_width(&partial, self.scroll_x, area.width as usize),
                    Style::default().fg(theme.muted).bg(theme.bg),
                )));
            }
        }
        if let Some(panel) = &self.json_panel {
            lines.push(Line::from(Span::styled(
                "── JSON ──".to_string(),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            )));
            for text in panel.iter().take(self.last_height / 2) {
                lines.push(Line::from(Span::styled(
                    clip_width(text, self.scroll_x, area.width as usize),
                    Style::default().fg(theme.string).bg(theme.bg),
                )));
            }
        }
        if self.search_mode {
            lines.push(Line::from(Span::styled(
                format!("/{}", self.search_query),
                Style::default().fg(theme.search_fg).bg(theme.search_bg),
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    fn paint_row(
        &self,
        row: &FoldedRow,
        selected: bool,
        width: u16,
        theme: &Theme,
    ) -> Line<'static> {
        let mut text = row.line.parsed.display.clone();
        if row.count > 1 {
            text.push_str(&format!("  ×{}", row.count));
        }
        let clipped = clip_width(&text, self.scroll_x, width as usize);
        let mut style = Style::default()
            .fg(level_color(row.line.parsed.level, theme))
            .bg(theme.bg);
        if selected {
            style = theme.selection_style();
        } else if self
            .matcher
            .as_ref()
            .is_some_and(|m| m.is_match(&row.line.parsed.display))
        {
            style = style.bg(theme.search_bg).fg(theme.search_fg);
        }
        Line::from(Span::styled(clipped, style))
    }

    pub fn status_left(&self) -> String {
        let mode = match self.mode {
            Mode::Follow => "ring",
            Mode::Browse => "file",
        };
        let eof = if self.eof { " eof" } else { "" };
        format!(
            "LOG {} {mode}  err {}  warn {}  {}{eof}  ≥{}  {}",
            self.title,
            self.error_count(),
            self.warn_count(),
            if self.follow { "follow" } else { "paused" },
            self.filter.label(),
            if self.fold { "fold" } else { "unfold" }
        )
    }

    pub fn status_right(&self) -> String {
        if self.search_mode {
            return format!("/{}", self.search_query);
        }
        if let Some(search) = &self.file_search {
            return format!("searching… {} hits", search.hits.len());
        }
        let dropped = self.ring.dropped();
        if dropped > 0 {
            format!(
                "{} kept, {} dropped • / search • Space pause",
                self.ring.len(),
                dropped
            )
        } else {
            format!("{} lines • / search • Space pause", self.visible_len())
        }
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Space", "Pause / resume auto-follow"),
            ("j / k", "Move; scrolling up pauses follow"),
            ("g / G", "Start / end"),
            ("b", "Toggle whole-file browse"),
            ("F / 0", "Cycle / clear level filter"),
            ("z", "Fold consecutive repeats"),
            ("J", "Pretty JSON of current line"),
            ("/", "Search; prefix ~ for regex"),
            ("n / N", "Next / previous match"),
            ("y", "Copy current line"),
        ]
    }

    fn visible_rows(&self) -> Vec<FoldedRow> {
        let filtered: Vec<LogLine> = self
            .ring
            .iter()
            .filter(|line| self.filter.allows(line.parsed.level))
            .cloned()
            .collect();
        fold_repeats(&filtered, self.fold)
    }

    fn browse_visible(&self) -> Vec<FoldedRow> {
        let filtered: Vec<LogLine> = self
            .browse_lines
            .iter()
            .map(|line| LogLine::from_raw(line.text.clone(), line.line_no, Some(line.offset)))
            .filter(|line| self.filter.allows(line.parsed.level))
            .collect();
        fold_repeats(&filtered, self.fold)
    }

    fn visible_len(&self) -> usize {
        if self.mode == Mode::Browse {
            self.browse_visible().len()
        } else {
            self.visible_rows().len()
        }
    }

    fn follow_view_start(&self) -> usize {
        let rows = self.visible_rows();
        let vh = self.last_height.max(1);
        if self.follow {
            rows.len().saturating_sub(vh)
        } else {
            self.cursor.saturating_sub(vh.saturating_sub(1))
        }
    }

    fn browse_view_start(&self, vh: usize) -> usize {
        self.browse_cursor.saturating_sub(vh.saturating_sub(1))
    }

    fn move_cursor(&mut self, delta: isize) {
        self.follow = false;
        if self.mode == Mode::Browse {
            self.move_browse(delta);
            return;
        }
        let len = self.visible_rows().len();
        if len == 0 {
            self.cursor = 0;
            return;
        }
        let next = self.cursor as isize + delta;
        self.cursor = next.clamp(0, (len - 1) as isize) as usize;
    }

    fn move_browse(&mut self, delta: isize) {
        self.ensure_browse_window();
        let len = self.browse_visible().len();
        if len == 0 {
            return;
        }
        let next = self.browse_cursor as isize + delta;
        if next < 0 {
            if self.browse_start > 1 {
                self.browse_start = self
                    .browse_start
                    .saturating_sub(self.page_lines() as u64 / 2)
                    .max(1);
                self.reload_browse_window();
                self.browse_cursor = self.browse_visible().len().saturating_sub(1);
            } else {
                self.browse_cursor = 0;
            }
            return;
        }
        if next as usize >= len {
            let last_line = self
                .browse_lines
                .last()
                .map(|l| l.line_no)
                .unwrap_or(self.browse_start);
            let at_eof = self
                .index
                .as_ref()
                .and_then(FileIndex::line_count)
                .is_some_and(|n| last_line >= n);
            if !at_eof {
                self.browse_start = last_line.saturating_add(1);
                self.reload_browse_window();
                self.browse_cursor = 0;
            } else {
                self.browse_cursor = len - 1;
            }
            return;
        }
        self.browse_cursor = next as usize;
    }

    fn page_lines(&self) -> usize {
        self.last_height.max(8)
    }

    fn jump_start(&mut self) {
        if self.index.is_some() {
            self.mode = Mode::Browse;
            self.browse_start = 1;
            self.reload_browse_window();
            self.browse_cursor = 0;
        } else {
            self.cursor = 0;
        }
    }

    fn jump_end(&mut self) {
        if self.mode == Mode::Browse {
            self.seek_browse_end();
        } else {
            self.cursor = self.visible_rows().len().saturating_sub(1);
        }
    }

    fn seek_browse_end(&mut self) {
        if let Some(index) = &self.index {
            if let Some(count) = index.line_count() {
                let page = self.page_lines() as u64;
                self.browse_start = count.saturating_sub(page).max(1);
            } else if let Ok((start, lines)) = index.read_tail(
                self.limits.window_bytes,
                self.page_lines().saturating_mul(4),
            ) {
                self.browse_lines = lines;
                self.browse_start = self
                    .browse_lines
                    .first()
                    .map(|l| l.line_no.max(1))
                    .unwrap_or(1);
                let _ = start;
                self.browse_cursor = self.browse_visible().len().saturating_sub(1);
                return;
            }
        }
        self.reload_browse_window();
        self.browse_cursor = self.browse_visible().len().saturating_sub(1);
    }

    fn toggle_browse(&mut self) {
        if self.index.is_none() {
            self.message = Some("whole-file browse needs a local file, not a pipe".into());
            return;
        }
        self.mode = match self.mode {
            Mode::Follow => Mode::Browse,
            Mode::Browse => Mode::Follow,
        };
        if self.mode == Mode::Browse {
            self.follow = false;
            if self.browse_lines.is_empty() {
                self.seek_browse_end();
            }
        }
    }

    fn ensure_browse_window(&mut self) {
        if self.browse_lines.is_empty() {
            self.reload_browse_window();
        }
    }

    fn reload_browse_window(&mut self) {
        let Some(index) = &self.index else {
            return;
        };
        let max_lines = self.page_lines().saturating_mul(4).max(32);
        match index.read_lines(
            self.browse_start,
            max_lines,
            self.limits.window_bytes as usize,
        ) {
            Ok(lines) => {
                self.browse_lines = lines;
            }
            Err(err) => {
                self.message = Some(format!("window read failed: {err}"));
                self.browse_lines.clear();
            }
        }
    }

    fn clamp_cursor(&mut self) {
        if self.mode == Mode::Browse {
            let len = self.browse_visible().len();
            self.browse_cursor = self.browse_cursor.min(len.saturating_sub(1));
        } else {
            let len = self.visible_rows().len();
            self.cursor = self.cursor.min(len.saturating_sub(1));
        }
    }

    fn toggle_json(&mut self) {
        if self.json_panel.is_some() {
            self.json_panel = None;
            return;
        }
        let Some(line) = self.current_log_line() else {
            self.message = Some("no current line".into());
            return;
        };
        let Some(json) = line.parsed.json.as_deref() else {
            self.message = Some("no JSON object on this line".into());
            return;
        };
        match pretty_json(json, self.limits.json_preview_bytes) {
            Some(pretty) => {
                self.json_panel = Some(pretty.lines().map(ToString::to_string).collect());
            }
            None => {
                self.message = Some("JSON is too large to pretty-print".into());
            }
        }
    }

    fn current_log_line(&self) -> Option<LogLine> {
        if self.mode == Mode::Browse {
            self.browse_visible()
                .get(self.browse_cursor)
                .map(|r| r.line.clone())
        } else {
            self.visible_rows().get(self.cursor).map(|r| r.line.clone())
        }
    }

    fn copy_current(&self) -> ViewerAction {
        match self.current_log_line() {
            Some(line) => ViewerAction::Copy {
                label: "log line".into(),
                text: line.parsed.display,
            },
            None => ViewerAction::None,
        }
    }

    fn run_search(&mut self) {
        match Matcher::compile(&self.search_query) {
            Ok(matcher) => {
                self.matcher = Some(matcher.clone());
                self.hit_cursor = 0;
                if let Source::File { path, .. } = &self.source {
                    match FileSearch::start(path, matcher, self.limits.clone()) {
                        Ok(search) => {
                            self.file_search = Some(search);
                            self.file_hits.clear();
                            self.message = Some("searching file…".into());
                        }
                        Err(err) => {
                            self.message = Some(format!("search failed: {err}"));
                        }
                    }
                } else {
                    self.ring_hits = search_ring(&self.ring, self.matcher.as_ref().unwrap());
                    if self.ring_hits.is_empty() {
                        self.message = Some("no matches in retained ring".into());
                    } else {
                        self.jump_hit(0);
                    }
                }
            }
            Err(err) => {
                self.message = Some(err);
            }
        }
    }

    fn jump_hit(&mut self, delta: isize) {
        if !self.file_hits.is_empty() {
            let len = self.file_hits.len() as isize;
            let next = (self.hit_cursor as isize + delta).rem_euclid(len) as usize;
            self.hit_cursor = next;
            let hit = self.file_hits[next].clone();
            self.mode = Mode::Browse;
            self.follow = false;
            if hit.line_no > 0 {
                self.browse_start = hit.line_no;
                self.reload_browse_window();
                self.browse_cursor = 0;
            } else if let Some(index) = &self.index
                && let Ok((_start, lines)) = index.read_byte_window(
                    hit.offset,
                    self.limits.window_bytes as usize,
                    self.page_lines().saturating_mul(4),
                )
            {
                self.browse_lines = lines;
                self.browse_cursor = 0;
            }
            return;
        }
        if self.ring_hits.is_empty() {
            return;
        }
        let len = self.ring_hits.len() as isize;
        let next = (self.hit_cursor as isize + delta).rem_euclid(len) as usize;
        self.hit_cursor = next;
        let ring_idx = self.ring_hits[next];
        // Map ring index onto visible folded rows by sequence.
        if let Some(seq) = self.ring.get(ring_idx).map(|l| l.seq) {
            let rows = self.visible_rows();
            if let Some(pos) = rows.iter().position(|r| r.line.seq == seq) {
                self.mode = Mode::Follow;
                self.follow = false;
                self.cursor = pos;
            }
        }
    }
}

fn level_color(level: LogLevel, theme: &Theme) -> ratatui::style::Color {
    match level {
        LogLevel::Fatal | LogLevel::Error => theme.error,
        LogLevel::Warn => theme.warning,
        LogLevel::Info => theme.info,
        LogLevel::Debug | LogLevel::Trace => theme.muted,
        LogLevel::Unknown => theme.fg,
    }
}

fn clip_width(text: &str, skip: usize, width: usize) -> String {
    let mut seen = 0usize;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if seen < skip {
            seen += w.max(1);
            continue;
        }
        if used + w > width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}
