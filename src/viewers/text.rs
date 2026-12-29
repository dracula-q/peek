use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::highlight::highlight_code;
use crate::host::{GutterMark, GutterMarkKind};
use crate::theme::Theme;

use super::ViewerAction;

type HighlightCache = (bool, ratatui::style::Color, Vec<Vec<(Style, String)>>);

pub struct TextViewer {
    raw: String,
    lang: String,
    lang_badge: String,
    lines: Vec<String>,
    highlighted_cache: Option<HighlightCache>,
    pub scroll_y: usize,
    pub scroll_x: usize,
    pub cursor_line: usize,
    last_viewport_height: usize,
    // Search
    pub search_mode: bool,
    pub search_query: String,
    matches: Vec<(usize, usize, usize)>, // (line_idx, byte_start, byte_len)
    current_match: Option<usize>,
    wrap: bool,
    marks: Vec<GutterMark>,
    last_area: Rect,
    select_anchor: Option<(usize, usize)>,
    select_end: Option<(usize, usize)>,
    selecting: bool,
}

impl TextViewer {
    pub fn new(content: &str, lang: &str) -> Self {
        let badge = if lang.eq_ignore_ascii_case("txt") || lang.is_empty() {
            "TEXT".to_string()
        } else {
            lang.to_ascii_uppercase()
        };
        Self::new_with_badge(content, lang, &badge)
    }

    pub fn new_with_badge(content: &str, lang: &str, badge: &str) -> Self {
        let lines: Vec<String> = if content.is_empty() {
            vec![String::new()]
        } else {
            content.lines().map(|l| l.replace('\t', "    ")).collect()
        };
        Self {
            raw: content.to_string(),
            lang: lang.to_string(),
            lang_badge: badge.to_string(),
            lines,
            highlighted_cache: None,
            scroll_y: 0,
            scroll_x: 0,
            cursor_line: 0,
            last_viewport_height: 24,
            search_mode: false,
            search_query: String::new(),
            matches: Vec::new(),
            current_match: None,
            wrap: false,
            marks: Vec::new(),
            last_area: Rect::default(),
            select_anchor: None,
            select_end: None,
            selecting: false,
        }
    }

    pub fn set_wrap(&mut self, wrap: bool) {
        self.wrap = wrap;
        if wrap {
            self.scroll_x = 0;
        }
    }

    pub fn wrap_enabled(&self) -> bool {
        self.wrap
    }

    pub fn set_marks(&mut self, marks: Vec<GutterMark>) {
        self.marks = marks;
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        let max_line = self.lines.len().saturating_sub(1);
        self.cursor_line = line_1based.saturating_sub(1).min(max_line);
        self.ensure_cursor_visible();
    }

    pub fn selection_text(&self) -> Option<String> {
        let (a, b) = self.normalized_selection()?;
        if a == b {
            return None;
        }
        let mut out = String::new();
        for line_idx in a.0..=b.0 {
            let line = self.lines.get(line_idx)?;
            let start = if line_idx == a.0 { a.1 } else { 0 };
            let end = if line_idx == b.0 {
                b.1
            } else {
                line.chars().count()
            };
            let slice: String = line
                .chars()
                .skip(start)
                .take(end.saturating_sub(start))
                .collect();
            if line_idx > a.0 {
                out.push('\n');
            }
            out.push_str(&slice);
        }
        if out.is_empty() { None } else { Some(out) }
    }

    fn normalized_selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let a = self.select_anchor?;
        let b = self.select_end?;
        if a <= b { Some((a, b)) } else { Some((b, a)) }
    }

    fn pos_from_mouse(&self, mouse_col: u16, mouse_row: u16, area: Rect) -> (usize, usize) {
        let row = self.scroll_y + mouse_row.saturating_sub(area.y) as usize;
        let row = row.min(self.lines.len().saturating_sub(1));
        let gutter = self.lines.len().max(1).to_string().len().max(3) + 3;
        let col_disp =
            (mouse_col.saturating_sub(area.x) as usize).saturating_sub(gutter) + self.scroll_x;
        let line = self.lines.get(row).map(String::as_str).unwrap_or("");
        let mut disp = 0usize;
        let mut col = 0usize;
        for ch in line.chars() {
            let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if disp + w > col_disp {
                break;
            }
            disp += w;
            col += 1;
        }
        (row, col)
    }

    pub fn lang_badge(&self) -> &str {
        &self.lang_badge
    }

    pub fn syntax_lang(&self) -> &str {
        &self.lang
    }

    pub fn reload(&mut self, content: &str) {
        self.raw = content.to_string();
        self.lines = if content.is_empty() {
            vec![String::new()]
        } else {
            content.lines().map(|l| l.replace('\t', "    ")).collect()
        };
        self.highlighted_cache = None;
        let max_line = self.lines.len().saturating_sub(1);
        self.cursor_line = self.cursor_line.min(max_line);
        self.scroll_y = self.scroll_y.min(max_line);
        if !self.search_query.is_empty() {
            self.recompute_matches();
        }
    }

    pub fn is_capturing_input(&self) -> bool {
        self.search_mode
    }

    fn ensure_highlighted(&mut self, theme: &Theme) {
        let is_light = theme.name.is_light();
        let bg = theme.bg;
        let needs = match &self.highlighted_cache {
            Some((l, b, _)) => *l != is_light || *b != bg,
            None => true,
        };
        if needs {
            let hl = highlight_code(&self.raw, &self.lang, is_light, bg);
            self.highlighted_cache = Some((is_light, bg, hl));
        }
    }

    fn recompute_matches(&mut self) {
        self.matches.clear();
        self.current_match = None;
        if self.search_query.is_empty() {
            return;
        }
        let needle = self.search_query.to_lowercase();
        for (idx, line) in self.lines.iter().enumerate() {
            let lower = line.to_lowercase();
            let mut start = 0;
            while let Some(pos) = lower[start..].find(&needle) {
                let abs = start + pos;
                self.matches.push((idx, abs, needle.len()));
                start = abs + needle.len().max(1);
            }
        }
        if !self.matches.is_empty() {
            let next = self
                .matches
                .iter()
                .position(|(line_idx, _, _)| *line_idx >= self.cursor_line)
                .unwrap_or(0);
            self.current_match = Some(next);
            self.jump_to_match(next);
        }
    }

    fn jump_to_match(&mut self, idx: usize) {
        if let Some(&(line_idx, _, _)) = self.matches.get(idx) {
            self.cursor_line = line_idx;
            let vh = self.last_viewport_height.max(1);
            if line_idx < self.scroll_y || line_idx >= self.scroll_y + vh {
                self.scroll_y = line_idx.saturating_sub(vh / 3);
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if self.search_mode {
            match key.code {
                KeyCode::Esc => {
                    self.search_mode = false;
                }
                KeyCode::Enter => {
                    self.search_mode = false;
                    self.recompute_matches();
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.recompute_matches();
                }
                KeyCode::Char(c) => {
                    self.search_query.push(c);
                    self.recompute_matches();
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        let max_line = self.lines.len().saturating_sub(1);
        let half = (self.last_viewport_height / 2).max(1);

        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.cursor_line = (self.cursor_line + 1).min(max_line);
                self.ensure_cursor_visible();
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.cursor_line = self.cursor_line.saturating_sub(1);
                self.ensure_cursor_visible();
            }
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                self.scroll_x = self.scroll_x.saturating_sub(4);
            }
            (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE) => {
                self.scroll_x = self.scroll_x.saturating_add(4);
            }
            (KeyCode::Char('0') | KeyCode::Home, KeyModifiers::NONE) => {
                self.scroll_x = 0;
            }
            (KeyCode::Char('$') | KeyCode::End, _) => {
                let width = self
                    .lines
                    .get(self.cursor_line)
                    .map(|l| l.width())
                    .unwrap_or(0);
                self.scroll_x = width.saturating_sub(40);
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) | (KeyCode::PageDown, _) => {
                let max_scroll = self
                    .lines
                    .len()
                    .saturating_sub(self.last_viewport_height.max(1));
                self.cursor_line = (self.cursor_line + half).min(max_line);
                self.scroll_y = (self.scroll_y + half).min(max_scroll);
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) | (KeyCode::PageUp, _) => {
                self.cursor_line = self.cursor_line.saturating_sub(half);
                self.scroll_y = self.scroll_y.saturating_sub(half);
            }
            (KeyCode::Char('g'), KeyModifiers::NONE) => {
                self.cursor_line = 0;
                self.scroll_y = 0;
            }
            (KeyCode::Char('G'), _) => {
                self.cursor_line = max_line;
                self.scroll_y =
                    max_line.saturating_sub(self.last_viewport_height.saturating_sub(1));
            }
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                self.search_mode = true;
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                if !self.matches.is_empty() {
                    let next = self
                        .current_match
                        .map(|i| (i + 1) % self.matches.len())
                        .unwrap_or(0);
                    self.current_match = Some(next);
                    self.jump_to_match(next);
                }
            }
            (KeyCode::Char('N'), _) => {
                if !self.matches.is_empty() {
                    let prev = self
                        .current_match
                        .map(|i| (i + self.matches.len() - 1) % self.matches.len())
                        .unwrap_or(0);
                    self.current_match = Some(prev);
                    self.jump_to_match(prev);
                }
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(sel) = self.selection_text() {
                    return ViewerAction::Copy {
                        label: "selection".to_string(),
                        text: sel,
                    };
                }
                if let Some(line) = self.lines.get(self.cursor_line) {
                    return ViewerAction::Copy {
                        label: format!("line {}", self.cursor_line + 1),
                        text: line.clone(),
                    };
                }
            }
            (KeyCode::Char('Y'), _) => {
                return ViewerAction::Copy {
                    label: "full document".to_string(),
                    text: self.raw.clone(),
                };
            }
            (KeyCode::Esc, _) => {
                self.search_query.clear();
                self.matches.clear();
                self.current_match = None;
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        let max_line = self.lines.len().saturating_sub(1);
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                let max_scroll = self
                    .lines
                    .len()
                    .saturating_sub(self.last_viewport_height.max(1));
                self.scroll_y = (self.scroll_y + 3).min(max_scroll);
                if self.cursor_line < self.scroll_y {
                    self.cursor_line = self.scroll_y;
                }
            }
            MouseEventKind::ScrollUp => {
                self.scroll_y = self.scroll_y.saturating_sub(3);
                let bottom =
                    (self.scroll_y + self.last_viewport_height.saturating_sub(1)).min(max_line);
                if self.cursor_line > bottom {
                    self.cursor_line = bottom;
                }
            }
            MouseEventKind::Down(_) if mouse.row >= area.y && mouse.row < area.y + area.height => {
                let pos = self.pos_from_mouse(mouse.column, mouse.row, area);
                if pos.0 <= max_line {
                    self.cursor_line = pos.0;
                    self.select_anchor = Some(pos);
                    self.select_end = Some(pos);
                    self.selecting = true;
                }
            }
            MouseEventKind::Drag(_) if self.selecting => {
                let pos = self.pos_from_mouse(mouse.column, mouse.row, area);
                self.select_end = Some(pos);
                self.cursor_line = pos.0.min(max_line);
            }
            MouseEventKind::Up(_) if self.selecting => {
                self.selecting = false;
                if let Some(sel) = self.selection_text() {
                    return ViewerAction::Copy {
                        label: "selection".to_string(),
                        text: sel,
                    };
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    fn ensure_cursor_visible(&mut self) {
        let vh = self.last_viewport_height.max(1);
        if self.cursor_line < self.scroll_y {
            self.scroll_y = self.cursor_line;
        } else if self.cursor_line >= self.scroll_y + vh {
            self.scroll_y = self.cursor_line + 1 - vh;
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if area.height == 0 || area.width == 0 {
            return;
        }

        let (content_area, search_area) = if self.search_mode {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(1), Constraint::Length(1)])
                .split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };

        self.last_viewport_height = content_area.height as usize;
        self.last_area = content_area;
        self.ensure_highlighted(theme);

        let total_lines = self.lines.len().max(1);
        let gutter_digits = total_lines.to_string().len().max(3);
        let active_match = self
            .current_match
            .and_then(|i| self.matches.get(i))
            .copied();

        let hl_lines = self
            .highlighted_cache
            .as_ref()
            .map(|(_, _, v)| v.as_slice())
            .unwrap_or(&[]);

        let mut render_lines = Vec::with_capacity(content_area.height as usize);
        let end = (self.scroll_y + content_area.height as usize).min(self.lines.len());

        let text_width = (content_area.width as usize)
            .saturating_sub(gutter_digits + 3)
            .max(8);
        let selection = self.normalized_selection();

        for idx in self.scroll_y..end {
            if render_lines.len() >= content_area.height as usize {
                break;
            }
            let is_cursor = idx == self.cursor_line;
            let row_bg = if is_cursor {
                theme.surface_alt
            } else {
                theme.bg
            };
            let mark = self.marks.iter().find(|m| m.line == idx + 1);
            let gutter_ch = match mark.map(|m| m.kind) {
                Some(GutterMarkKind::Added) => '+',
                Some(GutterMarkKind::Removed) => '-',
                Some(GutterMarkKind::Changed) => '~',
                Some(GutterMarkKind::Info) => '•',
                None => '│',
            };
            let mut spans = Vec::new();
            spans.push(Span::styled(
                format!("{:>width$} {gutter_ch} ", idx + 1, width = gutter_digits),
                Style::default()
                    .fg(if is_cursor { theme.accent } else { theme.muted })
                    .bg(row_bg),
            ));

            let raw_line = &self.lines[idx];
            if self.wrap {
                let wrapped = wrap_display(raw_line, text_width);
                for (widx, piece) in wrapped.iter().enumerate() {
                    if widx > 0 {
                        if render_lines.len() >= content_area.height as usize {
                            break;
                        }
                        render_lines
                            .push(Line::from(spans.clone()).style(Style::default().bg(row_bg)));
                        spans = vec![Span::styled(
                            format!("{:>width$} {gutter_ch} ", "", width = gutter_digits),
                            Style::default().fg(theme.muted).bg(row_bg),
                        )];
                    }
                    let selected = selection.is_some_and(|(a, b)| idx >= a.0 && idx <= b.0);
                    let style = if selected {
                        theme.selection_style()
                    } else {
                        Style::default().fg(theme.fg).bg(row_bg)
                    };
                    spans.push(Span::styled(piece.clone(), style));
                    if widx + 1 == wrapped.len() {
                        render_lines
                            .push(Line::from(spans.clone()).style(Style::default().bg(row_bg)));
                    }
                }
                continue;
            }

            if !self.search_query.is_empty() {
                let (sliced, byte_offset) =
                    slice_by_display_col_with_offset(raw_line, self.scroll_x);
                let adjusted_active = active_match.and_then(|(l, start, len)| {
                    if l == idx && start >= byte_offset {
                        Some((l, start - byte_offset, len))
                    } else {
                        None
                    }
                });
                spans.extend(highlight_search_in_line(
                    sliced,
                    &self.search_query,
                    idx,
                    adjusted_active,
                    Style::default().fg(theme.fg).bg(row_bg),
                    theme,
                ));
            } else if let Some(hl) = hl_lines.get(idx) {
                let mut skipped = 0usize;
                for (st, text) in hl {
                    let w = text.width();
                    if skipped + w <= self.scroll_x {
                        skipped += w;
                        continue;
                    }
                    let slice = if skipped < self.scroll_x {
                        slice_by_display_col(text, self.scroll_x - skipped)
                    } else {
                        text.as_str()
                    };
                    skipped += w;
                    spans.push(Span::styled(slice.to_string(), st.bg(row_bg)));
                }
            }

            render_lines.push(Line::from(spans).style(Style::default().bg(row_bg)));
        }

        frame.render_widget(
            Paragraph::new(render_lines).style(theme.base_style()),
            content_area,
        );

        if let Some(sa) = search_area {
            let count_info = if self.search_query.is_empty() {
                String::new()
            } else if self.matches.is_empty() {
                " [no matches]".to_string()
            } else {
                format!(
                    " [{}/{}]",
                    self.current_match.map(|i| i + 1).unwrap_or(0),
                    self.matches.len()
                )
            };
            let bar = Line::from(vec![
                Span::styled(
                    " /",
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.surface)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}█", self.search_query),
                    Style::default().fg(theme.fg).bg(theme.surface),
                ),
                Span::styled(
                    count_info,
                    Style::default().fg(theme.muted).bg(theme.surface),
                ),
            ]);
            frame.render_widget(Paragraph::new(bar).style(theme.surface_style()), sa);
        }
    }

    pub fn status_left(&self) -> String {
        let mut s = format!("Line {}/{}", self.cursor_line + 1, self.lines.len().max(1));
        if !self.search_query.is_empty() {
            s.push_str(&format!(
                " • /{}/ ({}/{})",
                self.search_query,
                self.current_match.map(|i| i + 1).unwrap_or(0),
                self.matches.len()
            ));
        }
        s
    }

    pub fn status_right(&self) -> String {
        let total = self.lines.len().max(1);
        let pct = ((self.cursor_line + 1) * 100) / total;
        format!("{pct}% • col {}", self.scroll_x + 1)
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k, ↑ / ↓", "Move line down / up"),
            ("h / l, 0 / $", "Horizontal scroll"),
            ("Ctrl-d / Ctrl-u", "Half-page down / up"),
            ("g / G", "Top / bottom of file"),
            ("/, n / N", "Search, next / previous match"),
            ("y / Y", "Copy current line / entire file"),
            ("Mouse drag", "Select text and copy on release"),
            ("Alt-z", "Word wrap is toggled by the host"),
        ]
    }
}

fn wrap_display(line: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![line.to_string()];
    }
    if line.is_empty() {
        return vec![String::new()];
    }
    let mut rows = Vec::new();
    let mut cur = String::new();
    let mut cols = 0usize;
    for ch in line.chars() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if cols + w > width && !cur.is_empty() {
            rows.push(std::mem::take(&mut cur));
            cols = 0;
        }
        cur.push(ch);
        cols += w;
    }
    rows.push(cur);
    rows
}

pub fn slice_by_display_col(s: &str, col_offset: usize) -> &str {
    slice_by_display_col_with_offset(s, col_offset).0
}

pub fn slice_by_display_col_with_offset(s: &str, col_offset: usize) -> (&str, usize) {
    if col_offset == 0 {
        return (s, 0);
    }
    let mut cols = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if cols >= col_offset {
            return (&s[byte_idx..], byte_idx);
        }
        cols += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
    }
    ("", s.len())
}

/// Highlight search occurrences safely across UTF-8 boundaries.
pub fn highlight_search_in_line<'a>(
    text: &'a str,
    query: &str,
    line_idx: usize,
    active_match: Option<(usize, usize, usize)>,
    base_style: Style,
    theme: &Theme,
) -> Vec<Span<'a>> {
    if query.is_empty() || text.is_empty() {
        return vec![Span::styled(text, base_style)];
    }
    let lower = text.to_lowercase();
    let needle = query.to_lowercase();
    if needle.is_empty() || lower.len() != text.len() {
        return vec![Span::styled(text, base_style)];
    }

    let mut spans = Vec::new();
    let mut cursor = 0;
    while let Some(slice_tail) = lower.get(cursor..)
        && let Some(pos) = slice_tail.find(&needle)
    {
        let abs = cursor + pos;
        let end = abs + needle.len();
        if !text.is_char_boundary(cursor)
            || !text.is_char_boundary(abs)
            || !text.is_char_boundary(end)
        {
            return vec![Span::styled(text, base_style)];
        }
        if abs > cursor
            && let Some(before) = text.get(cursor..abs)
        {
            spans.push(Span::styled(before, base_style));
        }
        let is_active = active_match.is_some_and(|(l, start, _)| l == line_idx && start == abs);
        let mstyle = if is_active {
            Style::default()
                .fg(theme.search_active_fg)
                .bg(theme.search_active_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.search_fg)
                .bg(theme.search_bg)
                .add_modifier(Modifier::BOLD)
        };
        if let Some(matched) = text.get(abs..end) {
            spans.push(Span::styled(matched, mstyle));
        }
        cursor = end;
    }
    if cursor < text.len()
        && let Some(rest) = text.get(cursor..)
    {
        spans.push(Span::styled(rest, base_style));
    }
    if spans.is_empty() {
        vec![Span::styled(text, base_style)]
    } else {
        spans
    }
}

/// Highlight search occurrences in-place across styled spans without losing colors, borders, or indentation.
pub fn highlight_line_in_place(
    line: &Line<'static>,
    query: &str,
    is_active_line: bool,
    theme: &Theme,
) -> Line<'static> {
    if query.is_empty() {
        return line.clone();
    }
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return line.clone();
    }
    let mstyle = if is_active_line {
        Style::default()
            .fg(theme.search_active_fg)
            .bg(theme.search_active_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme.search_fg)
            .bg(theme.search_bg)
            .add_modifier(Modifier::BOLD)
    };

    let mut out_spans: Vec<Span<'static>> = Vec::with_capacity(line.spans.len());
    for sp in &line.spans {
        let text = sp.content.as_ref();
        let lower = text.to_lowercase();
        if lower.len() != text.len() || !lower.contains(&needle) {
            out_spans.push(sp.clone());
            continue;
        }
        let mut cursor = 0usize;
        let mut fallback = false;
        let mut pieces: Vec<Span<'static>> = Vec::new();
        while let Some(tail) = lower.get(cursor..)
            && let Some(pos) = tail.find(&needle)
        {
            let abs = cursor + pos;
            let end = abs + needle.len();
            if !text.is_char_boundary(cursor)
                || !text.is_char_boundary(abs)
                || !text.is_char_boundary(end)
            {
                fallback = true;
                break;
            }
            if abs > cursor
                && let Some(before) = text.get(cursor..abs)
            {
                pieces.push(Span::styled(before.to_string(), sp.style));
            }
            if let Some(hit) = text.get(abs..end) {
                pieces.push(Span::styled(hit.to_string(), mstyle));
            }
            cursor = end;
        }
        if fallback {
            out_spans.push(sp.clone());
        } else {
            if cursor < text.len()
                && let Some(rest) = text.get(cursor..)
            {
                pieces.push(Span::styled(rest.to_string(), sp.style));
            }
            out_spans.extend(pieces);
        }
    }
    Line::from(out_spans).style(line.style)
}
