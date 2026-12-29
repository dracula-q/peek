use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::highlight::highlight_code;
use crate::theme::Theme;

const MAX_UNDO: usize = 100;

#[derive(Debug, Clone)]
struct EditorSnapshot {
    lines: Vec<String>,
    cursor_row: usize,
    cursor_col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorOutcome {
    Continue,
    Save { content: String, exit_after: bool },
    Exit { discarded: bool },
}

type HighlightCache = (bool, ratatui::style::Color, u64, Vec<Vec<(Style, String)>>);

pub struct InlineEditor {
    lines: Vec<String>,
    lang: String,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub scroll_y: usize,
    pub scroll_x: usize,
    pub dirty: bool,
    pub confirm_discard: bool,
    version: u64,
    trailing_newline: bool,
    undo_stack: Vec<EditorSnapshot>,
    hl_cache: Option<HighlightCache>,
    last_area: Rect,
    wrap: bool,
    select_anchor: Option<(usize, usize)>,
    select_end: Option<(usize, usize)>,
    selecting: bool,
}

impl InlineEditor {
    pub fn new(content: &str, lang: &str, start_line_1based: usize) -> Self {
        let trailing_newline = content.ends_with('\n') || content.is_empty();
        let mut lines: Vec<String> = if content.is_empty() {
            vec![String::new()]
        } else {
            content.lines().map(ToString::to_string).collect()
        };
        if lines.is_empty() {
            lines.push(String::new());
        }
        let cursor_row = start_line_1based
            .saturating_sub(1)
            .min(lines.len().saturating_sub(1));
        let scroll_y = cursor_row.saturating_sub(6);

        Self {
            lines,
            lang: lang.to_string(),
            cursor_row,
            cursor_col: 0,
            scroll_y,
            scroll_x: 0,
            dirty: false,
            confirm_discard: false,
            version: 1,
            trailing_newline,
            undo_stack: Vec::new(),
            hl_cache: None,
            last_area: Rect::default(),
            wrap: false,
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

    pub fn selection_text(&self) -> Option<String> {
        let a = self.select_anchor?;
        let b = self.select_end?;
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        if start == end {
            return None;
        }
        let mut out = String::new();
        for row in start.0..=end.0 {
            let line = self.lines.get(row)?;
            let s = if row == start.0 { start.1 } else { 0 };
            let e = if row == end.0 {
                end.1
            } else {
                line.chars().count()
            };
            if row > start.0 {
                out.push('\n');
            }
            out.extend(line.chars().skip(s).take(e.saturating_sub(s)));
        }
        if out.is_empty() { None } else { Some(out) }
    }

    pub fn text(&self) -> String {
        let mut out = self.lines.join("\n");
        if self.trailing_newline && !out.ends_with('\n') {
            out.push('\n');
        }
        out
    }

    pub fn mark_saved(&mut self) {
        self.dirty = false;
        self.confirm_discard = false;
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn current_line_char_len(&self) -> usize {
        self.lines
            .get(self.cursor_row)
            .map(|l| l.chars().count())
            .unwrap_or(0)
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(EditorSnapshot {
            lines: self.lines.clone(),
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
        });
    }

    fn mark_mutated(&mut self) {
        self.dirty = true;
        self.confirm_discard = false;
        self.version = self.version.wrapping_add(1);
    }

    fn char_to_byte_idx(s: &str, char_col: usize) -> usize {
        s.char_indices()
            .nth(char_col)
            .map(|(b, _)| b)
            .unwrap_or(s.len())
    }

    fn ensure_cursor_visible(&mut self) {
        let vh = (self.last_area.height as usize).max(1);
        if self.cursor_row < self.scroll_y {
            self.scroll_y = self.cursor_row;
        } else if self.cursor_row >= self.scroll_y + vh {
            self.scroll_y = self.cursor_row + 1 - vh;
        }

        if self.wrap {
            self.scroll_x = 0;
            return;
        }
        let gutter_w = self.lines.len().max(1).to_string().len().max(3) + 3;
        let text_w = (self.last_area.width as usize)
            .saturating_sub(gutter_w)
            .max(8);
        let disp_col = self.cursor_display_col();
        if disp_col < self.scroll_x {
            self.scroll_x = disp_col;
        } else if disp_col >= self.scroll_x + text_w {
            self.scroll_x = disp_col + 1 - text_w;
        }
    }

    fn cursor_display_col(&self) -> usize {
        self.lines
            .get(self.cursor_row)
            .map(|line| {
                line.chars()
                    .take(self.cursor_col)
                    .map(|ch| {
                        if ch == '\t' {
                            4
                        } else {
                            ch.width().unwrap_or(0)
                        }
                    })
                    .sum()
            })
            .unwrap_or(0)
    }

    fn ensure_highlighted(&mut self, theme: &Theme) {
        let is_light = theme.name.is_light();
        let bg = theme.bg;
        let needs = match &self.hl_cache {
            Some((l, b, v, _)) => *l != is_light || *b != bg || *v != self.version,
            None => true,
        };
        if needs {
            let joined = self.lines.join("\n");
            let hl = highlight_code(&joined, &self.lang, is_light, bg);
            self.hl_cache = Some((is_light, bg, self.version, hl));
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> EditorOutcome {
        // Save & stay
        if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.confirm_discard = false;
            return EditorOutcome::Save {
                content: self.text(),
                exit_after: false,
            };
        }

        // Save & exit
        if key.code == KeyCode::Char('x') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.confirm_discard = false;
            return EditorOutcome::Save {
                content: self.text(),
                exit_after: true,
            };
        }

        // Exit edit mode (Esc or Ctrl-e)
        if key.code == KeyCode::Esc
            || (key.code == KeyCode::Char('e') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            if !self.dirty || self.confirm_discard {
                return EditorOutcome::Exit {
                    discarded: self.dirty,
                };
            }
            self.confirm_discard = true;
            return EditorOutcome::Continue;
        }

        // Undo (Ctrl-z)
        if key.code == KeyCode::Char('z') && key.modifiers.contains(KeyModifiers::CONTROL) {
            if let Some(snap) = self.undo_stack.pop() {
                self.lines = snap.lines;
                self.cursor_row = snap.cursor_row.min(self.lines.len().saturating_sub(1));
                self.cursor_col = snap.cursor_col.min(self.current_line_char_len());
                self.dirty = !self.undo_stack.is_empty();
                self.confirm_discard = false;
                self.version = self.version.wrapping_add(1);
                self.ensure_cursor_visible();
            }
            return EditorOutcome::Continue;
        }

        // Delete current line (Ctrl-k)
        if key.code == KeyCode::Char('k') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.push_undo();
            if self.lines.len() == 1 {
                self.lines[0].clear();
                self.cursor_col = 0;
            } else {
                self.lines.remove(self.cursor_row);
                if self.cursor_row >= self.lines.len() {
                    self.cursor_row = self.lines.len() - 1;
                }
                self.cursor_col = self.cursor_col.min(self.current_line_char_len());
            }
            self.mark_mutated();
            self.ensure_cursor_visible();
            return EditorOutcome::Continue;
        }

        // Duplicate current line (Ctrl-d)
        if key.code == KeyCode::Char('d') && key.modifiers.contains(KeyModifiers::CONTROL) {
            if let Some(dup) = self.lines.get(self.cursor_row).cloned() {
                self.push_undo();
                self.cursor_row += 1;
                self.lines.insert(self.cursor_row, dup);
                self.mark_mutated();
                self.ensure_cursor_visible();
            }
            return EditorOutcome::Continue;
        }

        self.confirm_discard = false;

        match key.code {
            KeyCode::Up => {
                self.cursor_row = self.cursor_row.saturating_sub(1);
                self.cursor_col = self.cursor_col.min(self.current_line_char_len());
            }
            KeyCode::Down => {
                self.cursor_row = (self.cursor_row + 1).min(self.lines.len().saturating_sub(1));
                self.cursor_col = self.cursor_col.min(self.current_line_char_len());
            }
            KeyCode::Left => {
                if self.cursor_col > 0 {
                    self.cursor_col -= 1;
                } else if self.cursor_row > 0 {
                    self.cursor_row -= 1;
                    self.cursor_col = self.current_line_char_len();
                }
            }
            KeyCode::Right => {
                let len = self.current_line_char_len();
                if self.cursor_col < len {
                    self.cursor_col += 1;
                } else if self.cursor_row + 1 < self.lines.len() {
                    self.cursor_row += 1;
                    self.cursor_col = 0;
                }
            }
            KeyCode::Home => {
                self.cursor_col = 0;
            }
            KeyCode::End => {
                self.cursor_col = self.current_line_char_len();
            }
            KeyCode::PageUp => {
                let step = (self.last_area.height as usize).saturating_sub(2).max(1);
                self.cursor_row = self.cursor_row.saturating_sub(step);
                self.scroll_y = self.scroll_y.saturating_sub(step);
                self.cursor_col = self.cursor_col.min(self.current_line_char_len());
            }
            KeyCode::PageDown => {
                let vh = (self.last_area.height as usize).max(1);
                let step = vh.saturating_sub(2).max(1);
                let max_row = self.lines.len().saturating_sub(1);
                let max_scroll = self.lines.len().saturating_sub(vh);
                self.cursor_row = (self.cursor_row + step).min(max_row);
                self.scroll_y = (self.scroll_y + step).min(max_scroll);
                self.cursor_col = self.cursor_col.min(self.current_line_char_len());
            }
            KeyCode::Enter => {
                self.push_undo();
                if let Some(line) = self.lines.get_mut(self.cursor_row) {
                    let bidx = Self::char_to_byte_idx(line, self.cursor_col);
                    let tail = line.split_off(bidx);
                    // Preserve leading indentation of the previous line
                    let indent: String = line
                        .chars()
                        .take_while(|c| *c == ' ' || *c == '\t')
                        .collect();
                    let indent_chars = indent.chars().count();
                    let new_line = format!("{indent}{tail}");
                    self.cursor_row += 1;
                    self.lines.insert(self.cursor_row, new_line);
                    self.cursor_col = indent_chars;
                    self.mark_mutated();
                }
            }
            KeyCode::Backspace => {
                if self.cursor_col > 0 {
                    self.push_undo();
                    if let Some(line) = self.lines.get_mut(self.cursor_row) {
                        let start = Self::char_to_byte_idx(line, self.cursor_col - 1);
                        let end = Self::char_to_byte_idx(line, self.cursor_col);
                        line.replace_range(start..end, "");
                        self.cursor_col -= 1;
                        self.mark_mutated();
                    }
                } else if self.cursor_row > 0 {
                    self.push_undo();
                    let removed = self.lines.remove(self.cursor_row);
                    self.cursor_row -= 1;
                    if let Some(prev) = self.lines.get_mut(self.cursor_row) {
                        let prev_len = prev.chars().count();
                        prev.push_str(&removed);
                        self.cursor_col = prev_len;
                    }
                    self.mark_mutated();
                }
            }
            KeyCode::Delete => {
                let len = self.current_line_char_len();
                if self.cursor_col < len {
                    self.push_undo();
                    if let Some(line) = self.lines.get_mut(self.cursor_row) {
                        let start = Self::char_to_byte_idx(line, self.cursor_col);
                        let end = Self::char_to_byte_idx(line, self.cursor_col + 1);
                        line.replace_range(start..end, "");
                        self.mark_mutated();
                    }
                } else if self.cursor_row + 1 < self.lines.len() {
                    self.push_undo();
                    let next = self.lines.remove(self.cursor_row + 1);
                    if let Some(line) = self.lines.get_mut(self.cursor_row) {
                        line.push_str(&next);
                    }
                    self.mark_mutated();
                }
            }
            KeyCode::Tab => {
                self.push_undo();
                let spaces = match self.lang.as_str() {
                    "rs" | "py" | "go" | "c" | "cpp" | "java" => "    ",
                    _ => "  ",
                };
                if let Some(line) = self.lines.get_mut(self.cursor_row) {
                    let bidx = Self::char_to_byte_idx(line, self.cursor_col);
                    line.insert_str(bidx, spaces);
                    self.cursor_col += spaces.len();
                    self.mark_mutated();
                }
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.push_undo();
                if let Some(line) = self.lines.get_mut(self.cursor_row) {
                    let bidx = Self::char_to_byte_idx(line, self.cursor_col);
                    line.insert(bidx, c);
                    self.cursor_col += 1;
                    self.mark_mutated();
                }
            }
            _ => {}
        }

        self.ensure_cursor_visible();
        EditorOutcome::Continue
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) {
        let vh = (self.last_area.height as usize).max(1);
        let max_scroll = self.lines.len().saturating_sub(vh);
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                self.scroll_y = (self.scroll_y + 3).min(max_scroll);
            }
            MouseEventKind::ScrollUp => {
                self.scroll_y = self.scroll_y.saturating_sub(3);
            }
            MouseEventKind::Down(_)
                if mouse.row >= self.last_area.y
                    && mouse.row < self.last_area.y + self.last_area.height =>
            {
                let (row, col) = self.mouse_pos(mouse.column, mouse.row);
                self.cursor_row = row;
                self.cursor_col = col;
                self.select_anchor = Some((row, col));
                self.select_end = Some((row, col));
                self.selecting = true;
            }
            MouseEventKind::Drag(_) if self.selecting => {
                let (row, col) = self.mouse_pos(mouse.column, mouse.row);
                self.cursor_row = row;
                self.cursor_col = col;
                self.select_end = Some((row, col));
            }
            MouseEventKind::Up(_) => {
                self.selecting = false;
            }
            _ => {}
        }
    }

    fn mouse_pos(&self, column: u16, row: u16) -> (usize, usize) {
        let r = (self.scroll_y + (row.saturating_sub(self.last_area.y) as usize))
            .min(self.lines.len().saturating_sub(1));
        let gutter_w = self.lines.len().max(1).to_string().len().max(3) + 3;
        let click_disp = (column.saturating_sub(self.last_area.x) as usize)
            .saturating_sub(gutter_w)
            + self.scroll_x;
        let mut col = 0usize;
        if let Some(line) = self.lines.get(r) {
            let mut disp = 0usize;
            for ch in line.chars() {
                let cw = if ch == '\t' {
                    4
                } else {
                    ch.width().unwrap_or(0)
                };
                if disp + cw > click_disp {
                    break;
                }
                disp += cw;
                col += 1;
            }
        }
        (r, col)
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme, file_backed: bool) {
        if area.height < 2 || area.width < 10 {
            return;
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(area);

        let banner_area = chunks[0];
        let edit_area = chunks[1];
        self.last_area = edit_area;

        // 1. Editor mode banner
        let banner_line = if self.confirm_discard {
            Line::from(vec![
                Span::styled(
                    " UNSAVED CHANGES ",
                    Style::default()
                        .fg(theme.selection_fg)
                        .bg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "  [Ctrl-s] Save  [Ctrl-x] Save & Exit  [Esc again] Discard & Exit",
                    Style::default()
                        .fg(theme.warning)
                        .bg(theme.surface)
                        .add_modifier(Modifier::BOLD),
                ),
            ])
        } else {
            let state_badge = if self.dirty { " EDIT ● " } else { " EDIT " };
            let save_hint = if file_backed {
                " [Ctrl-s] save  [Ctrl-x] save & exit  [Ctrl-z] undo  [Ctrl-k] del line  [Esc] view"
            } else {
                " [Ctrl-s] apply to view  [Ctrl-z] undo  [Ctrl-k] del line  [Esc] view (stdin)"
            };
            Line::from(vec![
                Span::styled(
                    state_badge,
                    Style::default()
                        .fg(theme.selection_fg)
                        .bg(if self.dirty {
                            theme.warning
                        } else {
                            theme.success
                        })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    save_hint,
                    Style::default().fg(theme.muted).bg(theme.surface),
                ),
            ])
        };
        frame.render_widget(
            Paragraph::new(banner_line).style(theme.surface_style()),
            banner_area,
        );

        // 2. Editable lines with syntax highlighting & visible block cursor
        self.ensure_highlighted(theme);
        let gutter_digits = self.lines.len().max(1).to_string().len().max(3);
        let vh = edit_area.height as usize;
        let end = (self.scroll_y + vh).min(self.lines.len());
        let hl_lines = self
            .hl_cache
            .as_ref()
            .map(|(_, _, _, v)| v.as_slice())
            .unwrap_or(&[]);

        let mut render_lines = Vec::with_capacity(vh);
        for row_idx in self.scroll_y..end {
            let is_cur = row_idx == self.cursor_row;
            let row_bg = if is_cur { theme.surface_alt } else { theme.bg };
            let mut spans = vec![Span::styled(
                format!("{:>width$} │ ", row_idx + 1, width = gutter_digits),
                Style::default()
                    .fg(if is_cur { theme.accent } else { theme.muted })
                    .bg(row_bg),
            )];

            if is_cur {
                // Render active line char-by-char so the block cursor sits cleanly on exact UTF-8 char
                let line = self.lines.get(row_idx).map(String::as_str).unwrap_or("");
                let mut disp = 0usize;
                let mut cursor_drawn = false;
                for (c_idx, ch) in line.chars().enumerate() {
                    let s = if ch == '\t' {
                        "    ".to_string()
                    } else {
                        ch.to_string()
                    };
                    let cw = s.width();
                    if disp + cw <= self.scroll_x {
                        disp += cw;
                        continue;
                    }
                    disp += cw;
                    if c_idx == self.cursor_col {
                        cursor_drawn = true;
                        spans.push(Span::styled(
                            s,
                            Style::default()
                                .fg(theme.selection_fg)
                                .bg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        spans.push(Span::styled(s, Style::default().fg(theme.fg).bg(row_bg)));
                    }
                }
                if !cursor_drawn {
                    spans.push(Span::styled(
                        " ",
                        Style::default().fg(theme.selection_fg).bg(theme.accent),
                    ));
                }
            } else if self.wrap {
                let line = self.lines.get(row_idx).map(String::as_str).unwrap_or("");
                let gutter_w = gutter_digits + 3;
                let text_w = (edit_area.width as usize).saturating_sub(gutter_w).max(8);
                let mut piece = String::new();
                let mut cols = 0usize;
                for ch in line.chars() {
                    let s = if ch == '\t' { "    " } else { "" };
                    let shown = if ch == '\t' { s } else { "" };
                    let _ = shown;
                    let cw = if ch == '\t' {
                        4
                    } else {
                        ch.width().unwrap_or(0)
                    };
                    if cols + cw > text_w && !piece.is_empty() {
                        spans.push(Span::styled(
                            std::mem::take(&mut piece),
                            Style::default().fg(theme.fg).bg(row_bg),
                        ));
                        break;
                    }
                    if ch == '\t' {
                        piece.push_str("    ");
                    } else {
                        piece.push(ch);
                    }
                    cols += cw;
                }
                spans.push(Span::styled(
                    piece,
                    Style::default().fg(theme.fg).bg(row_bg),
                ));
            } else if let Some(hl) = hl_lines.get(row_idx) {
                let mut skipped = 0usize;
                for (st, txt) in hl {
                    let w = txt.width();
                    if skipped + w <= self.scroll_x {
                        skipped += w;
                        continue;
                    }
                    let piece = if skipped < self.scroll_x {
                        crate::viewers::text::slice_by_display_col(txt, self.scroll_x - skipped)
                    } else {
                        txt.as_str()
                    };
                    skipped += w;
                    spans.push(Span::styled(piece.to_string(), st.bg(row_bg)));
                }
            }

            render_lines.push(Line::from(spans).style(Style::default().bg(row_bg)));
        }

        frame.render_widget(
            Paragraph::new(render_lines).style(theme.base_style()),
            edit_area,
        );
    }

    pub fn status_left(&self) -> String {
        let mod_flag = if self.dirty { " [modified]" } else { "" };
        format!(
            "EDIT • Ln {}, Col {}{mod_flag}",
            self.cursor_row + 1,
            self.cursor_col + 1
        )
    }

    pub fn status_right(&self) -> String {
        format!("{} lines • [Ctrl-s] save [Esc] view", self.lines.len())
    }
}
