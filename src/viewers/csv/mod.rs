pub mod filter;
pub mod parser;
pub mod stats;

pub use crate::data;

use std::cmp::Ordering;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::theme::Theme;
use crate::viewers::ViewerAction;
use crate::viewers::markdown::layout::truncate_display;

use self::data::transform::SourceFormat;
use self::data::viewers::TransformPanel;
use self::filter::RowFilter;
use self::parser::{CsvData, format_csv_row, is_null_like, parse_numeric};
use self::stats::{ColumnStats, compute_column_stats, format_number};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputMode {
    Normal,
    Search,
    Filter,
}

pub struct CsvViewer {
    force_tsv: bool,
    data: CsvData,
    headers: Vec<String>,
    /// Indices into `data.data_rows()` after filtering + sorting.
    visible_rows: Vec<usize>,
    pub selected_row: usize,
    pub selected_col: usize,
    pub scroll_y: usize,
    pub scroll_x: usize,
    pub sort_state: Option<(usize, SortDir)>,
    // Search
    input_mode: InputMode,
    pub search_query: String,
    search_matches: Vec<(usize, usize)>, // (visible_row_idx, col_idx)
    current_match: Option<usize>,
    // Filter
    pub filter_query: String,
    filter_error: Option<String>,
    // Drawers & Modals
    pub show_stats: bool,
    cached_stats: Option<(usize, usize, ColumnStats)>, // (col_idx, version, stats)
    data_version: usize,
    pub inspect_cell: bool,
    // Layout bookkeeping for mouse
    last_table_area: Rect,
    last_viewport_rows: usize,
    last_visible_cols: Vec<(usize, u16, u16)>, // (col_idx, x_start, width)
    source: String,
    transform: Option<TransformPanel>,
}

impl CsvViewer {
    pub fn new(content: &str, force_tsv: bool) -> Self {
        let data = CsvData::parse(content, force_tsv, true);
        let headers = data.headers();
        let row_count = data.data_rows().len();
        let visible_rows = (0..row_count).collect();
        Self {
            force_tsv,
            data,
            headers,
            visible_rows,
            selected_row: 0,
            selected_col: 0,
            scroll_y: 0,
            scroll_x: 0,
            sort_state: None,
            input_mode: InputMode::Normal,
            search_query: String::new(),
            search_matches: Vec::new(),
            current_match: None,
            filter_query: String::new(),
            filter_error: None,
            show_stats: false,
            cached_stats: None,
            data_version: 1,
            inspect_cell: false,
            last_table_area: Rect::default(),
            last_viewport_rows: 20,
            last_visible_cols: Vec::new(),
            source: content.to_string(),
            transform: None,
        }
    }

    pub fn reload(&mut self, content: &str) {
        self.source = content.to_string();
        self.transform = None;
        let has_header = self.data.has_header;
        self.data = CsvData::parse(content, self.force_tsv, has_header);
        self.headers = self.data.headers();
        if self.selected_col >= self.data.num_cols {
            self.selected_col = self.data.num_cols.saturating_sub(1);
        }
        self.rebuild_view();
    }

    pub fn is_capturing_input(&self) -> bool {
        self.input_mode != InputMode::Normal || self.inspect_cell || self.transform.is_some()
    }

    pub fn visible_row_count(&self) -> usize {
        self.visible_rows.len()
    }

    pub fn total_row_count(&self) -> usize {
        self.data.data_rows().len()
    }

    pub fn column_count(&self) -> usize {
        self.data.num_cols
    }

    pub fn delimiter(&self) -> u8 {
        self.data.delimiter
    }

    pub fn current_line(&self) -> usize {
        self.visible_rows
            .get(self.selected_row)
            .map(|&raw_idx| raw_idx + if self.data.has_header { 2 } else { 1 })
            .unwrap_or(1)
    }

    pub fn selected_cell_value(&self) -> Option<&str> {
        let &raw_idx = self.visible_rows.get(self.selected_row)?;
        let row = self.data.data_rows().get(raw_idx)?;
        row.get(self.selected_col).map(String::as_str)
    }

    pub fn apply_sort(&mut self, col: usize, dir: SortDir) {
        if col >= self.data.num_cols {
            return;
        }
        self.sort_state = Some((col, dir));
        self.rebuild_view();
    }

    pub fn apply_filter(&mut self, query: &str) {
        self.filter_query = query.to_string();
        self.rebuild_view();
    }

    fn rebuild_view(&mut self) {
        let rows = self.data.data_rows();
        self.filter_error = None;

        let filter = match RowFilter::parse(&self.filter_query, &self.headers) {
            Ok(f) => f,
            Err(err) => {
                self.filter_error = Some(err);
                RowFilter::All
            }
        };

        let mut indices: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| if filter.matches(row) { Some(i) } else { None })
            .collect();

        if let Some((col, dir)) = self.sort_state
            && col < self.data.num_cols
        {
            indices.sort_by(|&a, &b| {
                let va = rows[a].get(col).map(String::as_str).unwrap_or("");
                let vb = rows[b].get(col).map(String::as_str).unwrap_or("");
                compare_cells(va, vb, dir)
            });
        }

        self.visible_rows = indices;
        self.data_version = self.data_version.wrapping_add(1);
        self.cached_stats = None;

        let max_r = self.visible_rows.len().saturating_sub(1);
        self.selected_row = self.selected_row.min(max_r);
        self.scroll_y = self.scroll_y.min(max_r);

        if !self.search_query.is_empty() {
            self.recompute_search(false);
        }
    }

    fn recompute_search(&mut self, jump: bool) {
        self.search_matches.clear();
        self.current_match = None;
        if self.search_query.is_empty() {
            return;
        }
        let needle = self.search_query.to_lowercase();
        let rows = self.data.data_rows();
        for (vis_idx, &raw_idx) in self.visible_rows.iter().enumerate() {
            if let Some(row) = rows.get(raw_idx) {
                for (c_idx, cell) in row.iter().enumerate() {
                    if cell.to_lowercase().contains(&needle) {
                        self.search_matches.push((vis_idx, c_idx));
                    }
                }
            }
        }
        if !self.search_matches.is_empty() {
            let next = self
                .search_matches
                .iter()
                .position(|&(r, c)| {
                    r > self.selected_row || (r == self.selected_row && c >= self.selected_col)
                })
                .unwrap_or(0);
            self.current_match = Some(next);
            if jump {
                self.jump_to_match(next);
            }
        }
    }

    fn jump_to_match(&mut self, idx: usize) {
        if let Some(&(r, c)) = self.search_matches.get(idx) {
            self.selected_row = r;
            self.selected_col = c;
            self.ensure_cursor_visible();
        }
    }

    fn ensure_cursor_visible(&mut self) {
        let vh = self.last_viewport_rows.max(1);
        if self.selected_row < self.scroll_y {
            self.scroll_y = self.selected_row;
        } else if self.selected_row >= self.scroll_y + vh {
            self.scroll_y = self.selected_row + 1 - vh;
        }
        if self.selected_col < self.scroll_x {
            self.scroll_x = self.selected_col;
        } else if let Some(&(last_col, _, _)) = self.last_visible_cols.last()
            && self.selected_col > last_col
        {
            self.scroll_x = self
                .selected_col
                .saturating_sub(self.last_visible_cols.len().saturating_sub(1));
        }
    }

    fn ensure_stats(&mut self) -> Option<&ColumnStats> {
        if self.selected_col >= self.data.num_cols {
            return None;
        }
        let needs = match &self.cached_stats {
            Some((c, v, _)) => *c != self.selected_col || *v != self.data_version,
            None => true,
        };
        if needs {
            let col_name = self
                .headers
                .get(self.selected_col)
                .cloned()
                .unwrap_or_else(|| format!("col_{}", self.selected_col + 1));
            let rows = self.data.data_rows();
            let col = self.selected_col;
            let iter = self.visible_rows.iter().map(|&raw_idx| {
                rows.get(raw_idx)
                    .and_then(|r| r.get(col))
                    .map(String::as_str)
                    .unwrap_or("")
            });
            let st = compute_column_stats(&col_name, iter);
            self.cached_stats = Some((col, self.data_version, st));
        }
        self.cached_stats.as_ref().map(|(_, _, st)| st)
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if let Some(panel) = self.transform.as_mut() {
            let action = panel.handle_key(key);
            if TransformPanel::wants_close(&action) {
                self.transform = None;
                return ViewerAction::None;
            }
            return action;
        }

        if self.inspect_cell {
            match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {
                    self.inspect_cell = false;
                }
                KeyCode::Char('y') => {
                    if let Some(val) = self.selected_cell_value() {
                        return ViewerAction::Copy {
                            label: "cell value".to_string(),
                            text: val.to_string(),
                        };
                    }
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        match self.input_mode {
            InputMode::Search => {
                match key.code {
                    KeyCode::Esc => self.input_mode = InputMode::Normal,
                    KeyCode::Enter => {
                        self.input_mode = InputMode::Normal;
                        self.recompute_search(true);
                    }
                    KeyCode::Backspace => {
                        self.search_query.pop();
                        self.recompute_search(true);
                    }
                    KeyCode::Char(c) => {
                        self.search_query.push(c);
                        self.recompute_search(true);
                    }
                    _ => {}
                }
                return ViewerAction::None;
            }
            InputMode::Filter => {
                match key.code {
                    KeyCode::Esc => self.input_mode = InputMode::Normal,
                    KeyCode::Enter => {
                        self.input_mode = InputMode::Normal;
                        self.rebuild_view();
                    }
                    KeyCode::Backspace => {
                        self.filter_query.pop();
                        self.rebuild_view();
                    }
                    KeyCode::Char(c) => {
                        self.filter_query.push(c);
                        self.rebuild_view();
                    }
                    _ => {}
                }
                return ViewerAction::None;
            }
            InputMode::Normal => {}
        }

        let max_row = self.visible_rows.len().saturating_sub(1);
        let max_col = self.data.num_cols.saturating_sub(1);
        let half = (self.last_viewport_rows / 2).max(1);

        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.selected_row = (self.selected_row + 1).min(max_row);
                self.ensure_cursor_visible();
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.selected_row = self.selected_row.saturating_sub(1);
                self.ensure_cursor_visible();
            }
            (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE) => {
                self.selected_col = (self.selected_col + 1).min(max_col);
                self.ensure_cursor_visible();
            }
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                self.selected_col = self.selected_col.saturating_sub(1);
                self.ensure_cursor_visible();
            }
            (KeyCode::Char('0') | KeyCode::Home, KeyModifiers::NONE) => {
                self.selected_col = 0;
                self.scroll_x = 0;
            }
            (KeyCode::Char('$') | KeyCode::End, _) => {
                self.selected_col = max_col;
                self.scroll_x = max_col;
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) | (KeyCode::PageDown, _) => {
                let max_scroll = self
                    .visible_rows
                    .len()
                    .saturating_sub(self.last_viewport_rows.max(1));
                self.selected_row = (self.selected_row + half).min(max_row);
                self.scroll_y = (self.scroll_y + half).min(max_scroll);
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) | (KeyCode::PageUp, _) => {
                self.selected_row = self.selected_row.saturating_sub(half);
                self.scroll_y = self.scroll_y.saturating_sub(half);
            }
            (KeyCode::Char('g'), KeyModifiers::NONE) => {
                self.selected_row = 0;
                self.scroll_y = 0;
            }
            (KeyCode::Char('G'), _) => {
                self.selected_row = max_row;
                self.scroll_y = max_row.saturating_sub(self.last_viewport_rows.saturating_sub(1));
            }
            (KeyCode::Char('s'), KeyModifiers::NONE) => {
                let next = match self.sort_state {
                    Some((c, SortDir::Asc)) if c == self.selected_col => None,
                    _ => Some((self.selected_col, SortDir::Asc)),
                };
                self.sort_state = next;
                self.rebuild_view();
            }
            (KeyCode::Char('S'), _) => {
                let next = match self.sort_state {
                    Some((c, SortDir::Desc)) if c == self.selected_col => None,
                    _ => Some((self.selected_col, SortDir::Desc)),
                };
                self.sort_state = next;
                self.rebuild_view();
            }
            (KeyCode::Char('H'), _) => {
                self.data.has_header = !self.data.has_header;
                self.headers = self.data.headers();
                self.rebuild_view();
                return ViewerAction::Status(if self.data.has_header {
                    "Header row: enabled".to_string()
                } else {
                    "Header row: disabled (synthetic col_1..N)".to_string()
                });
            }
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                self.input_mode = InputMode::Search;
            }
            (KeyCode::Char('f'), KeyModifiers::NONE) => {
                self.input_mode = InputMode::Filter;
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                if !self.search_matches.is_empty() {
                    let next = self
                        .current_match
                        .map(|i| (i + 1) % self.search_matches.len())
                        .unwrap_or(0);
                    self.current_match = Some(next);
                    self.jump_to_match(next);
                }
            }
            (KeyCode::Char('N'), _) => {
                if !self.search_matches.is_empty() {
                    let prev = self
                        .current_match
                        .map(|i| (i + self.search_matches.len() - 1) % self.search_matches.len())
                        .unwrap_or(0);
                    self.current_match = Some(prev);
                    self.jump_to_match(prev);
                }
            }
            (KeyCode::Char('i'), KeyModifiers::NONE) => {
                self.show_stats = !self.show_stats;
            }
            (KeyCode::Char('t'), KeyModifiers::NONE) => {
                let src = if self.force_tsv {
                    SourceFormat::Tsv
                } else {
                    SourceFormat::Csv
                };
                self.transform = Some(TransformPanel::open(
                    self.source.clone(),
                    src,
                    if self.force_tsv {
                        "stdin.tsv".into()
                    } else {
                        "stdin.csv".into()
                    },
                    std::env::current_dir().ok(),
                ));
            }
            (KeyCode::Enter, _) => {
                if self.selected_cell_value().is_some() {
                    self.inspect_cell = true;
                }
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(val) = self.selected_cell_value() {
                    return ViewerAction::Copy {
                        label: format!(
                            "cell ({}, {})",
                            self.headers
                                .get(self.selected_col)
                                .map(String::as_str)
                                .unwrap_or("col"),
                            self.selected_row + 1
                        ),
                        text: val.to_string(),
                    };
                }
            }
            (KeyCode::Char('Y'), _) => {
                if let Some(&raw_idx) = self.visible_rows.get(self.selected_row)
                    && let Some(row) = self.data.data_rows().get(raw_idx)
                {
                    let csv_line = format_csv_row(row, self.data.delimiter);
                    return ViewerAction::Copy {
                        label: format!("row {} (CSV)", self.selected_row + 1),
                        text: csv_line,
                    };
                }
            }
            (KeyCode::Char('J'), _) => {
                if let Some(&raw_idx) = self.visible_rows.get(self.selected_row)
                    && let Some(row) = self.data.data_rows().get(raw_idx)
                {
                    let mut map = serde_json::Map::new();
                    for (i, cell) in row.iter().enumerate() {
                        let key = self
                            .headers
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| format!("col_{}", i + 1));
                        map.insert(key, serde_json::Value::String(cell.clone()));
                    }
                    let json = serde_json::to_string_pretty(&serde_json::Value::Object(map))
                        .unwrap_or_default();
                    return ViewerAction::Copy {
                        label: format!("row {} (JSON)", self.selected_row + 1),
                        text: json,
                    };
                }
            }
            (KeyCode::Esc, _) => {
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.search_matches.clear();
                    self.current_match = None;
                } else if !self.filter_query.is_empty() {
                    self.filter_query.clear();
                    self.rebuild_view();
                } else if self.show_stats {
                    self.show_stats = false;
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        if self.inspect_cell {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.inspect_cell = false;
            }
            return ViewerAction::None;
        }

        let max_row = self.visible_rows.len().saturating_sub(1);
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                let max_scroll = self
                    .visible_rows
                    .len()
                    .saturating_sub(self.last_viewport_rows.max(1));
                self.scroll_y = (self.scroll_y + 3).min(max_scroll);
                if self.selected_row < self.scroll_y {
                    self.selected_row = self.scroll_y;
                }
            }
            MouseEventKind::ScrollUp => {
                self.scroll_y = self.scroll_y.saturating_sub(3);
                let bottom =
                    (self.scroll_y + self.last_viewport_rows.saturating_sub(1)).min(max_row);
                if self.selected_row > bottom {
                    self.selected_row = bottom;
                }
            }
            MouseEventKind::Down(_) => {
                let ta = self.last_table_area;
                if mouse.column >= ta.x
                    && mouse.column < ta.x + ta.width
                    && mouse.row >= ta.y
                    && mouse.row < ta.y + ta.height
                {
                    // Find clicked column
                    let clicked_col = self
                        .last_visible_cols
                        .iter()
                        .find(|&&(_, x, w)| mouse.column >= x && mouse.column < x + w)
                        .map(|&(c, _, _)| c);

                    if mouse.row == ta.y {
                        // Clicked frozen header -> focus & cycle sort
                        if let Some(col) = clicked_col {
                            self.selected_col = col;
                            let next = match self.sort_state {
                                Some((c, SortDir::Asc)) if c == col => Some((col, SortDir::Desc)),
                                Some((c, SortDir::Desc)) if c == col => None,
                                _ => Some((col, SortDir::Asc)),
                            };
                            self.sort_state = next;
                            self.rebuild_view();
                        }
                    } else if mouse.row >= ta.y + 2 {
                        let rel_row = (mouse.row - (ta.y + 2)) as usize;
                        let target_row = self.scroll_y + rel_row;
                        if target_row <= max_row {
                            self.selected_row = target_row;
                        }
                        if let Some(col) = clicked_col {
                            self.selected_col = col;
                        }
                    }
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if area.height < 3 || area.width < 10 {
            return;
        }

        let show_bar = self.input_mode != InputMode::Normal
            || !self.filter_query.is_empty()
            || !self.search_query.is_empty();

        let (main_area, bar_area) = if show_bar {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(3), Constraint::Length(1)])
                .split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };

        let show_stats_now = self.show_stats && main_area.width >= 68;
        let (table_area, stats_area) = if show_stats_now {
            let drawer_w = (main_area.width / 3).clamp(28, 38);
            let chunks = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Min(30), Constraint::Length(drawer_w)])
                .split(main_area);
            (chunks[0], Some(chunks[1]))
        } else {
            (main_area, None)
        };

        self.last_table_area = table_area;
        self.last_viewport_rows = table_area.height.saturating_sub(2) as usize;

        self.render_table(frame, table_area, theme);

        if let Some(sa) = stats_area {
            self.render_stats_drawer(frame, sa, theme);
        }

        if let Some(ba) = bar_area {
            self.render_bottom_bar(frame, ba, theme);
        }

        if self.inspect_cell {
            self.render_cell_modal(frame, area, theme);
        }

        if let Some(panel) = &self.transform {
            panel.render(frame, area, theme);
        }
    }

    fn render_table(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let total_rows = self.data.data_rows().len();
        let idx_w = total_rows.max(1).to_string().len().max(3) + 2;

        // Keep selected_col visible horizontally even across terminal resizes or stats drawer toggle
        if self.selected_col < self.scroll_x {
            self.scroll_x = self.selected_col;
        }
        let max_x = area.x + area.width;
        let compute_cols = |start_col: usize| -> Vec<(usize, u16, u16)> {
            let mut cols = Vec::new();
            let mut x = area.x + idx_w as u16 + 1;
            for c in start_col..self.data.num_cols {
                let desired = self.data.col_widths.get(c).copied().unwrap_or(12) as u16;
                if x + 4 > max_x && !cols.is_empty() {
                    break;
                }
                let avail = max_x.saturating_sub(x);
                let w = desired.min(avail).max(4);
                cols.push((c, x, w));
                x = x.saturating_add(w + 1);
                if x >= max_x {
                    break;
                }
            }
            cols
        };

        let mut visible_cols = compute_cols(self.scroll_x);
        while self.selected_col < self.data.num_cols
            && self.scroll_x < self.selected_col
            && !visible_cols.iter().any(|&(c, _, w)| {
                let desired = self.data.col_widths.get(c).copied().unwrap_or(12) as u16;
                c == self.selected_col && w >= desired
            })
        {
            self.scroll_x += 1;
            visible_cols = compute_cols(self.scroll_x);
        }
        self.last_visible_cols = visible_cols.clone();

        let mut lines: Vec<Line> = Vec::with_capacity(area.height as usize);

        // 1. Frozen header row
        let header_bg = theme.surface;
        let mut header_spans = vec![
            Span::styled(
                format!("{:>width$}", "#", width = idx_w.saturating_sub(1)),
                Style::default()
                    .fg(theme.muted)
                    .bg(header_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" │", Style::default().fg(theme.border).bg(header_bg)),
        ];

        for &(c, _, w) in &visible_cols {
            let name = self.headers.get(c).map(String::as_str).unwrap_or("");
            let arrow = match self.sort_state {
                Some((sc, SortDir::Asc)) if sc == c => " ▲",
                Some((sc, SortDir::Desc)) if sc == c => " ▼",
                _ => "",
            };
            let inner_w = (w as usize).saturating_sub(1);
            let label_max = inner_w.saturating_sub(arrow.width());
            let label = format!("{}{}", truncate_display(name, label_max), arrow);
            let pad = inner_w.saturating_sub(label.width());
            let is_active_col = c == self.selected_col;
            let st = if is_active_col {
                Style::default()
                    .fg(theme.accent)
                    .bg(header_bg)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default()
                    .fg(theme.fg)
                    .bg(header_bg)
                    .add_modifier(Modifier::BOLD)
            };
            header_spans.push(Span::styled(format!(" {label}{}", " ".repeat(pad)), st));
            header_spans.push(Span::styled(
                "│",
                Style::default().fg(theme.border).bg(header_bg),
            ));
        }
        lines.push(Line::from(header_spans).style(Style::default().bg(header_bg)));

        // 2. Header separator line
        let mut sep = "─".repeat(idx_w);
        sep.push('┼');
        for &(_, _, w) in &visible_cols {
            sep.push_str(&"─".repeat(w as usize));
            sep.push('┼');
        }
        lines.push(Line::from(Span::styled(
            truncate_display(&sep, area.width as usize),
            Style::default().fg(theme.border).bg(theme.bg),
        )));

        // 3. Virtualized visible data rows
        let vh = self.last_viewport_rows;
        let rows = self.data.data_rows();
        let needle = self.search_query.to_lowercase();
        let active_match = self
            .current_match
            .and_then(|i| self.search_matches.get(i))
            .copied();

        if self.visible_rows.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (no matching rows)",
                Style::default().fg(theme.muted).bg(theme.bg),
            )));
        } else {
            let end = (self.scroll_y + vh).min(self.visible_rows.len());
            for vis_idx in self.scroll_y..end {
                let raw_idx = self.visible_rows[vis_idx];
                let row = &rows[raw_idx];
                let is_sel_row = vis_idx == self.selected_row;
                let row_bg = if is_sel_row {
                    theme.surface_alt
                } else {
                    theme.bg
                };

                let mut row_spans = vec![
                    Span::styled(
                        format!("{:>width$}", raw_idx + 1, width = idx_w.saturating_sub(1)),
                        Style::default()
                            .fg(if is_sel_row {
                                theme.accent
                            } else {
                                theme.muted
                            })
                            .bg(row_bg),
                    ),
                    Span::styled(" │", Style::default().fg(theme.border).bg(row_bg)),
                ];

                for &(c, _, w) in &visible_cols {
                    let cell = row.get(c).map(String::as_str).unwrap_or("");
                    let single_line = cell.lines().next().unwrap_or("");
                    let inner_w = (w as usize).saturating_sub(1);
                    let clipped = if single_line.width() > inner_w {
                        let cut = truncate_display(single_line, inner_w.saturating_sub(1));
                        format!("{cut}…")
                    } else {
                        single_line.to_string()
                    };
                    let pad = inner_w.saturating_sub(clipped.width());

                    let is_num = parse_numeric(cell).is_some();
                    let is_null = is_null_like(cell);
                    let is_active_cell = is_sel_row && c == self.selected_col;
                    let is_search_hit = !needle.is_empty() && cell.to_lowercase().contains(&needle);
                    let is_active_hit = active_match == Some((vis_idx, c));

                    let cell_style = if is_active_cell {
                        theme.selection_style()
                    } else if is_active_hit {
                        Style::default()
                            .fg(theme.search_active_fg)
                            .bg(theme.search_active_bg)
                            .add_modifier(Modifier::BOLD)
                    } else if is_search_hit {
                        Style::default().fg(theme.search_fg).bg(theme.search_bg)
                    } else if is_null {
                        Style::default()
                            .fg(theme.null)
                            .bg(row_bg)
                            .add_modifier(Modifier::ITALIC)
                    } else if is_num {
                        Style::default().fg(theme.number).bg(row_bg)
                    } else {
                        Style::default().fg(theme.fg).bg(row_bg)
                    };

                    let formatted = if is_num {
                        format!(" {}{clipped}", " ".repeat(pad))
                    } else {
                        format!(" {clipped}{}", " ".repeat(pad))
                    };
                    row_spans.push(Span::styled(formatted, cell_style));
                    row_spans.push(Span::styled(
                        "│",
                        Style::default().fg(theme.border).bg(row_bg),
                    ));
                }
                lines.push(Line::from(row_spans).style(Style::default().bg(row_bg)));
            }
        }

        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    fn render_stats_drawer(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let block = Block::default()
            .title(" Column Stats [i] ")
            .borders(Borders::LEFT | Borders::TOP | Borders::BOTTOM)
            .border_style(theme.active_border_style())
            .style(theme.base_style());
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let Some(st) = self.ensure_stats().cloned() else {
            return;
        };

        let w = inner.width as usize;
        let mut lines = vec![
            Line::from(vec![
                Span::styled("Column: ", Style::default().fg(theme.muted).bg(theme.bg)),
                Span::styled(
                    truncate_display(&st.col_name, w.saturating_sub(8)),
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(Span::styled(
                "─".repeat(w),
                Style::default().fg(theme.border).bg(theme.bg),
            )),
            stat_kv("Rows", &st.total_rows.to_string(), theme.fg, theme),
            stat_kv("Non-empty", &st.non_empty.to_string(), theme.success, theme),
            stat_kv("Nulls/empty", &st.nulls.to_string(), theme.warning, theme),
            stat_kv("Unique", &st.unique.to_string(), theme.info, theme),
        ];

        if let Some(num) = &st.numeric {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                "Numeric Distribution",
                Style::default()
                    .fg(theme.accent_secondary)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            )));
            lines.push(stat_kv("Min", &format_number(num.min), theme.number, theme));
            lines.push(stat_kv("Max", &format_number(num.max), theme.number, theme));
            lines.push(stat_kv("Sum", &format_number(num.sum), theme.number, theme));
            lines.push(stat_kv(
                "Mean",
                &format_number(num.mean),
                theme.number,
                theme,
            ));
            lines.push(stat_kv(
                "Median",
                &format_number(num.median),
                theme.number,
                theme,
            ));
            lines.push(stat_kv(
                "Std Dev",
                &format_number(num.std_dev),
                theme.muted,
                theme,
            ));

            lines.push(Line::default());
            lines.push(Line::from(vec![
                Span::styled("Sparkline: ", Style::default().fg(theme.muted).bg(theme.bg)),
                Span::styled(
                    num.sparkline.clone(),
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));

            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                "Histogram",
                Style::default()
                    .fg(theme.muted)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            )));
            let max_c = num.bins.iter().map(|b| b.2).max().unwrap_or(1).max(1);
            let bar_max = w.saturating_sub(15).max(4);
            for (lo, _, c) in &num.bins {
                let len = ((*c * bar_max) as f64 / max_c as f64).round() as usize;
                let bar = "█".repeat(len.max(usize::from(*c > 0)));
                let lbl = format!("{:>7} ", format_number(*lo));
                lines.push(Line::from(vec![
                    Span::styled(lbl, Style::default().fg(theme.muted).bg(theme.bg)),
                    Span::styled(bar, Style::default().fg(theme.accent).bg(theme.bg)),
                    Span::styled(format!(" {c}"), Style::default().fg(theme.fg).bg(theme.bg)),
                ]));
            }
        } else {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                "Top 5 Values",
                Style::default()
                    .fg(theme.accent_secondary)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            )));
            let max_c = st.top_values.first().map(|v| v.1).unwrap_or(1).max(1);
            let bar_max = w.saturating_sub(10).clamp(4, 16);
            for (val, count) in &st.top_values {
                let pct = (*count * 100) / st.non_empty.max(1);
                let len = ((*count * bar_max) as f64 / max_c as f64).round() as usize;
                let bar = "▓".repeat(len.max(1));
                lines.push(Line::from(vec![Span::styled(
                    truncate_display(val, w.saturating_sub(8)),
                    Style::default().fg(theme.fg).bg(theme.bg),
                )]));
                lines.push(Line::from(vec![
                    Span::styled(
                        format!(" {bar}"),
                        Style::default().fg(theme.string).bg(theme.bg),
                    ),
                    Span::styled(
                        format!(" {count} ({pct}%)"),
                        Style::default().fg(theme.muted).bg(theme.bg),
                    ),
                ]));
            }
        }

        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), inner);
    }

    fn render_bottom_bar(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let line = match self.input_mode {
            InputMode::Search => {
                let info = if self.search_query.is_empty() {
                    String::new()
                } else {
                    format!(
                        " [{}/{}]",
                        self.current_match.map(|i| i + 1).unwrap_or(0),
                        self.search_matches.len()
                    )
                };
                Line::from(vec![
                    Span::styled(
                        " Search /",
                        Style::default()
                            .fg(theme.accent)
                            .bg(theme.surface)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{}█", self.search_query),
                        Style::default().fg(theme.fg).bg(theme.surface),
                    ),
                    Span::styled(info, Style::default().fg(theme.muted).bg(theme.surface)),
                ])
            }
            InputMode::Filter => {
                let status = if let Some(err) = &self.filter_error {
                    format!(" [err: {err}]")
                } else {
                    format!(
                        " [Showing {} / {} rows]",
                        self.visible_rows.len(),
                        self.data.data_rows().len()
                    )
                };
                Line::from(vec![
                    Span::styled(
                        " Filter: ",
                        Style::default()
                            .fg(theme.warning)
                            .bg(theme.surface)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{}█", self.filter_query),
                        Style::default().fg(theme.fg).bg(theme.surface),
                    ),
                    Span::styled(
                        status,
                        Style::default()
                            .fg(if self.filter_error.is_some() {
                                theme.error
                            } else {
                                theme.success
                            })
                            .bg(theme.surface),
                    ),
                ])
            }
            InputMode::Normal => {
                let mut spans = Vec::new();
                if !self.filter_query.is_empty() {
                    spans.push(Span::styled(
                        format!(" Filter: {} ", self.filter_query),
                        Style::default()
                            .fg(theme.warning)
                            .bg(theme.surface)
                            .add_modifier(Modifier::BOLD),
                    ));
                    spans.push(Span::styled(
                        format!(
                            "(Showing {} / {} rows) ",
                            self.visible_rows.len(),
                            self.data.data_rows().len()
                        ),
                        Style::default().fg(theme.success).bg(theme.surface),
                    ));
                }
                if !self.search_query.is_empty() {
                    spans.push(Span::styled(
                        format!(
                            " /{}/ ({}/{})",
                            self.search_query,
                            self.current_match.map(|i| i + 1).unwrap_or(0),
                            self.search_matches.len()
                        ),
                        Style::default().fg(theme.accent).bg(theme.surface),
                    ));
                }
                spans.push(Span::styled(
                    "  [Esc] clear",
                    Style::default().fg(theme.muted).bg(theme.surface),
                ));
                Line::from(spans)
            }
        };

        frame.render_widget(Paragraph::new(line).style(theme.surface_style()), area);
    }

    fn render_cell_modal(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let popup_w = (area.width * 72 / 100).max(32).min(area.width);
        let popup_h = (area.height * 60 / 100).max(8).min(area.height);
        let x = area.x + (area.width.saturating_sub(popup_w)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_h)) / 2;
        let modal = Rect::new(x, y, popup_w, popup_h);

        frame.render_widget(Clear, modal);

        let col_name = self
            .headers
            .get(self.selected_col)
            .map(String::as_str)
            .unwrap_or("col");
        let raw_val = self.selected_cell_value().unwrap_or("");
        // Pretty-print if cell contains JSON!
        let display_val = if (raw_val.trim().starts_with('{') || raw_val.trim().starts_with('['))
            && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw_val)
            && let Ok(pretty) = serde_json::to_string_pretty(&parsed)
        {
            pretty
        } else {
            raw_val.to_string()
        };

        let block = Block::default()
            .title(format!(
                " Cell [{}, row {}] — [y] copy, [Esc/Enter] close ",
                col_name,
                self.selected_row + 1
            ))
            .borders(Borders::ALL)
            .border_style(theme.active_border_style())
            .style(theme.base_style());
        let inner = block.inner(modal);
        frame.render_widget(block, modal);

        let p = Paragraph::new(display_val)
            .style(theme.base_style())
            .wrap(Wrap { trim: false });
        frame.render_widget(p, inner);
    }

    pub fn status_left(&self) -> String {
        let total = self.data.data_rows().len();
        let shown = self.visible_rows.len();
        let mut s = if shown == total {
            format!(
                "{total} rows × {} cols ({})",
                self.data.num_cols,
                self.data.delimiter_label()
            )
        } else {
            format!(
                "Showing {shown} / {total} rows × {} cols",
                self.data.num_cols
            )
        };
        if let Some((col, dir)) = self.sort_state
            && let Some(h) = self.headers.get(col)
        {
            let arrow = match dir {
                SortDir::Asc => "▲",
                SortDir::Desc => "▼",
            };
            s.push_str(&format!(" • sort: {h} {arrow}"));
        }
        s
    }

    pub fn status_right(&self) -> String {
        if self.data.num_cols == 0 {
            return "empty table".to_string();
        }
        let col_name = self
            .headers
            .get(self.selected_col)
            .map(String::as_str)
            .unwrap_or("-");
        let row_num = if self.visible_rows.is_empty() {
            0
        } else {
            self.selected_row + 1
        };
        format!(
            "row {row_num}/{} • col {}/{} ({col_name})",
            self.visible_rows.len(),
            self.selected_col + 1,
            self.data.num_cols,
        )
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("h / j / k / l", "Move active cell left / down / up / right"),
            ("0 / $, g / G", "First/last column, first/last row"),
            ("Ctrl-d / Ctrl-u", "Half-page down / up"),
            ("s / S", "Sort column ascending / descending"),
            ("f", "Live filter (substring, /regex/, col > 500, a == b)"),
            ("/, n / N", "Search cells, next / previous match"),
            ("i", "Toggle Column Statistics & Sparkline drawer"),
            ("H", "Toggle first row as header"),
            ("Enter", "Inspect full wrapped cell (auto-formats JSON)"),
            ("y / Y / J", "Copy cell / row as CSV / row as JSON"),
            (
                "t",
                "Transform CSV to JSON/YAML/TSV with preview, copy, save-as",
            ),
        ]
    }
}

fn stat_kv(label: &str, value: &str, color: ratatui::style::Color, theme: &Theme) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("{label:<12}"),
            Style::default().fg(theme.muted).bg(theme.bg),
        ),
        Span::styled(
            value.to_string(),
            Style::default()
                .fg(color)
                .bg(theme.bg)
                .add_modifier(Modifier::BOLD),
        ),
    ])
}

/// Smart numeric-aware comparator that always keeps empty/null cells at the bottom.
pub fn compare_cells(a: &str, b: &str, dir: SortDir) -> Ordering {
    let a_null = is_null_like(a);
    let b_null = is_null_like(b);
    match (a_null, b_null) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }

    let ord = match (parse_numeric(a), parse_numeric(b)) {
        (Some(na), Some(nb)) => na.total_cmp(&nb),
        _ => a.to_lowercase().cmp(&b.to_lowercase()),
    };
    match dir {
        SortDir::Asc => ord,
        SortDir::Desc => ord.reverse(),
    }
}
