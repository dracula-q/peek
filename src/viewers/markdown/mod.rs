pub mod images;
pub mod layout;
pub mod parser;

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect, Size};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui_image::picker::Picker;
use ratatui_image::sliced::{SignedPosition, SlicedImage};
use unicode_width::UnicodeWidthStr;

use crate::theme::{Theme, ThemeName};
use crate::viewers::ViewerAction;
use crate::viewers::text::highlight_line_in_place;

use self::images::ImageManager;
use self::layout::{LayoutResult, build_layout, truncate_display};
use self::parser::{ParsedMarkdown, parse_markdown};

pub struct MarkdownViewer {
    doc: ParsedMarkdown,
    images: ImageManager,
    layout: LayoutResult,
    cached_layout_key: Option<(usize, bool, ThemeName)>,
    pub scroll_y: usize,
    pub full_width: bool,
    pub show_toc: bool,
    pub toc_focused: bool,
    pub toc_selected: usize,
    last_doc_area: Rect,
    last_toc_area: Rect,
    last_toc_scroll_start: usize,
    // Search
    pub search_mode: bool,
    pub search_query: String,
    matches: Vec<(usize, usize, usize)>,
    current_match: Option<usize>,
    // Image modal inspector
    pub inspecting_image: Option<usize>,
}

impl MarkdownViewer {
    pub fn new(
        content: &str,
        base_dir: Option<&Path>,
        picker: Picker,
        full_width: bool,
    ) -> Self {
        let doc = parse_markdown(content);
        let mut images = ImageManager::new(picker);
        images.load_all(&doc.images, base_dir);
        let show_toc = doc.toc.len() >= 2;
        Self {
            doc,
            images,
            layout: LayoutResult::empty(),
            cached_layout_key: None,
            scroll_y: 0,
            full_width,
            show_toc,
            toc_focused: false,
            toc_selected: 0,
            last_doc_area: Rect::default(),
            last_toc_area: Rect::default(),
            last_toc_scroll_start: 0,
            search_mode: false,
            search_query: String::new(),
            matches: Vec::new(),
            current_match: None,
            inspecting_image: None,
        }
    }

    pub fn reload(&mut self, content: &str, base_dir: Option<&Path>) {
        self.doc = parse_markdown(content);
        self.images.load_all(&self.doc.images, base_dir);
        self.cached_layout_key = None;
        if self.toc_selected >= self.doc.toc.len() {
            self.toc_selected = self.doc.toc.len().saturating_sub(1);
        }
        if let Some(img_idx) = self.inspecting_image
            && img_idx >= self.doc.images.len()
        {
            self.inspecting_image = None;
        }
    }

    pub fn is_capturing_input(&self) -> bool {
        self.search_mode || self.inspecting_image.is_some()
    }

    pub fn parsed(&self) -> &ParsedMarkdown {
        &self.doc
    }

    fn ensure_layout(&mut self, doc_width: usize, theme: &Theme) {
        let key = (doc_width, self.full_width, theme.name);
        if self.cached_layout_key != Some(key) {
            self.layout = build_layout(&self.doc, &self.images, doc_width, self.full_width, theme);
            self.cached_layout_key = Some(key);
            let max_scroll = self.max_scroll();
            self.scroll_y = self.scroll_y.min(max_scroll);
            if !self.search_query.is_empty() {
                self.recompute_matches(false);
            }
            self.sync_toc_to_scroll();
        }
    }

    fn max_scroll(&self) -> usize {
        let vh = (self.last_doc_area.height as usize).max(1);
        self.layout.lines.len().saturating_sub(vh)
    }

    fn sync_toc_to_scroll(&mut self) {
        if self.layout.heading_lines.is_empty() {
            return;
        }
        let anchor = self.scroll_y + 2;
        let mut active = 0usize;
        for (idx, &line_no) in self.layout.heading_lines.iter().enumerate() {
            if line_no <= anchor {
                active = idx;
            } else {
                break;
            }
        }
        if !self.toc_focused {
            self.toc_selected = active;
        }
    }

    fn recompute_matches(&mut self, jump: bool) {
        self.matches.clear();
        self.current_match = None;
        if self.search_query.is_empty() {
            return;
        }
        let needle = self.search_query.to_lowercase();
        for (line_idx, rl) in self.layout.lines.iter().enumerate() {
            let lower = rl.plain.to_lowercase();
            let mut start = 0;
            while let Some(pos) = lower[start..].find(&needle) {
                let abs = start + pos;
                self.matches.push((line_idx, abs, needle.len()));
                start = abs + needle.len().max(1);
            }
        }
        if !self.matches.is_empty() {
            let next = self
                .matches
                .iter()
                .position(|(line_idx, _, _)| *line_idx >= self.scroll_y)
                .unwrap_or(0);
            self.current_match = Some(next);
            if jump {
                self.jump_to_match(next);
            }
        }
    }

    fn jump_to_match(&mut self, idx: usize) {
        if let Some(&(line_idx, _, _)) = self.matches.get(idx) {
            let vh = (self.last_doc_area.height as usize).max(1);
            self.scroll_y = line_idx.saturating_sub(vh / 3).min(self.max_scroll());
            self.sync_toc_to_scroll();
        }
    }

    fn nearest_code_block(&self) -> Option<usize> {
        let vh = (self.last_doc_area.height as usize).max(1);
        let mid = self.scroll_y + vh / 3;
        // Prefer a code block intersecting the viewport
        for &(idx, start, end) in &self.layout.code_block_ranges {
            if end >= self.scroll_y && start <= self.scroll_y + vh {
                return Some(idx);
            }
        }
        // Otherwise nearest by line distance
        self.layout
            .code_block_ranges
            .iter()
            .min_by_key(|&&(_, start, end)| {
                if mid < start {
                    start - mid
                } else {
                    mid.saturating_sub(end)
                }
            })
            .map(|&(idx, _, _)| idx)
    }

    fn nearest_image(&self) -> Option<usize> {
        if self.doc.images.is_empty() {
            return None;
        }
        let vh = (self.last_doc_area.height as usize).max(1);
        let view_end = self.scroll_y + vh;
        // First check visible lines
        for line in self
            .layout
            .lines
            .iter()
            .skip(self.scroll_y)
            .take(vh)
        {
            if let Some(idx) = line.image_idx {
                return Some(idx);
            }
        }
        // Otherwise nearest image line in document
        let mid = (self.scroll_y + view_end) / 2;
        self.layout
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, rl)| rl.image_idx.map(|idx| (i, idx)))
            .min_by_key(|&(i, _)| i.abs_diff(mid))
            .map(|(_, idx)| idx)
    }

    fn active_link_in_view(&self) -> Option<&str> {
        let vh = (self.last_doc_area.height as usize).max(1);
        self.layout
            .lines
            .iter()
            .skip(self.scroll_y)
            .take(vh)
            .find_map(|rl| rl.link_url.as_deref())
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if self.inspecting_image.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Char('i') | KeyCode::Char('q') | KeyCode::Enter => {
                    self.inspecting_image = None;
                }
                KeyCode::Char('n') | KeyCode::Right | KeyCode::Char('l') => {
                    if let Some(idx) = self.inspecting_image
                        && !self.doc.images.is_empty()
                    {
                        self.inspecting_image = Some((idx + 1) % self.doc.images.len());
                    }
                }
                KeyCode::Char('p') | KeyCode::Left | KeyCode::Char('h') => {
                    if let Some(idx) = self.inspecting_image
                        && !self.doc.images.is_empty()
                    {
                        self.inspecting_image =
                            Some((idx + self.doc.images.len() - 1) % self.doc.images.len());
                    }
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        if self.search_mode {
            match key.code {
                KeyCode::Esc => {
                    self.search_mode = false;
                }
                KeyCode::Enter => {
                    self.search_mode = false;
                    self.recompute_matches(true);
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.recompute_matches(true);
                }
                KeyCode::Char(c) => {
                    self.search_query.push(c);
                    self.recompute_matches(true);
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        // ToC focused navigation
        if self.toc_focused && self.show_toc && !self.doc.toc.is_empty() {
            match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.toc_selected = (self.toc_selected + 1).min(self.doc.toc.len() - 1);
                    return ViewerAction::None;
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.toc_selected = self.toc_selected.saturating_sub(1);
                    return ViewerAction::None;
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some(&target_line) = self.layout.heading_lines.get(self.toc_selected) {
                        self.scroll_y = target_line.min(self.max_scroll());
                    }
                    self.toc_focused = false;
                    return ViewerAction::None;
                }
                KeyCode::Esc | KeyCode::Tab | KeyCode::Char('l') | KeyCode::Right => {
                    self.toc_focused = false;
                    return ViewerAction::None;
                }
                KeyCode::Char('t') => {
                    self.show_toc = false;
                    self.toc_focused = false;
                    self.cached_layout_key = None;
                    return ViewerAction::None;
                }
                _ => {}
            }
        }

        let max_scroll = self.max_scroll();
        let half = ((self.last_doc_area.height as usize) / 2).max(1);

        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.scroll_y = (self.scroll_y + 1).min(max_scroll);
                self.sync_toc_to_scroll();
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.scroll_y = self.scroll_y.saturating_sub(1);
                self.sync_toc_to_scroll();
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) | (KeyCode::PageDown, _) => {
                self.scroll_y = (self.scroll_y + half).min(max_scroll);
                self.sync_toc_to_scroll();
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) | (KeyCode::PageUp, _) => {
                self.scroll_y = self.scroll_y.saturating_sub(half);
                self.sync_toc_to_scroll();
            }
            (KeyCode::Char('g') | KeyCode::Home, KeyModifiers::NONE) => {
                self.scroll_y = 0;
                self.sync_toc_to_scroll();
            }
            (KeyCode::Char('G') | KeyCode::End, _) => {
                self.scroll_y = max_scroll;
                self.sync_toc_to_scroll();
            }
            (KeyCode::Char('t'), KeyModifiers::NONE) => {
                self.show_toc = !self.show_toc;
                if !self.show_toc {
                    self.toc_focused = false;
                }
                self.cached_layout_key = None;
            }
            (KeyCode::Tab, KeyModifiers::NONE) => {
                if self.doc.toc.is_empty() {
                    return ViewerAction::Status("No headings in document".to_string());
                }
                if !self.show_toc {
                    self.show_toc = true;
                    self.toc_focused = true;
                    self.cached_layout_key = None;
                } else {
                    self.toc_focused = !self.toc_focused;
                }
            }
            (KeyCode::Char('W'), _) => {
                self.full_width = !self.full_width;
                self.cached_layout_key = None;
                return ViewerAction::Status(if self.full_width {
                    "Width: full-width".to_string()
                } else {
                    "Width: readable (92 cols)".to_string()
                });
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(idx) = self.nearest_code_block()
                    && let Some(cb) = self.doc.code_blocks.get(idx)
                {
                    let label = if cb.lang.is_empty() {
                        format!("code block #{}", idx + 1)
                    } else {
                        format!("{} code block", cb.lang)
                    };
                    return ViewerAction::Copy {
                        label,
                        text: cb.code.clone(),
                    };
                }
                return ViewerAction::Status("No code block to copy".to_string());
            }
            (KeyCode::Char('i'), KeyModifiers::NONE) => {
                if let Some(idx) = self.nearest_image() {
                    self.inspecting_image = Some(idx);
                } else {
                    return ViewerAction::Status("No images in document".to_string());
                }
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
            (KeyCode::Esc, _) => {
                self.search_query.clear();
                self.matches.clear();
                self.current_match = None;
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        if self.inspecting_image.is_some() {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.inspecting_image = None;
            }
            return ViewerAction::None;
        }

        let in_toc = self.show_toc
            && !self.doc.toc.is_empty()
            && mouse.column >= self.last_toc_area.x
            && mouse.column < self.last_toc_area.x + self.last_toc_area.width
            && mouse.row >= self.last_toc_area.y
            && mouse.row < self.last_toc_area.y + self.last_toc_area.height;

        match mouse.kind {
            MouseEventKind::ScrollDown => {
                if in_toc {
                    self.toc_selected =
                        (self.toc_selected + 1).min(self.doc.toc.len().saturating_sub(1));
                } else {
                    self.scroll_y = (self.scroll_y + 3).min(self.max_scroll());
                    self.sync_toc_to_scroll();
                }
            }
            MouseEventKind::ScrollUp => {
                if in_toc {
                    self.toc_selected = self.toc_selected.saturating_sub(1);
                } else {
                    self.scroll_y = self.scroll_y.saturating_sub(3);
                    self.sync_toc_to_scroll();
                }
            }
            MouseEventKind::Down(_) => {
                if in_toc {
                    let top_border = self.last_toc_area.y;
                    let bot_border = self
                        .last_toc_area
                        .y
                        .saturating_add(self.last_toc_area.height.saturating_sub(1));
                    if mouse.row > top_border && mouse.row < bot_border {
                        let clicked = self.last_toc_scroll_start
                            + (mouse.row - top_border - 1) as usize;
                        if clicked < self.doc.toc.len() {
                            self.toc_selected = clicked;
                            if let Some(&target_line) = self.layout.heading_lines.get(clicked) {
                                self.scroll_y = target_line.min(self.max_scroll());
                            }
                        }
                    }
                } else if mouse.row >= self.last_doc_area.y
                    && mouse.row < self.last_doc_area.y + self.last_doc_area.height
                {
                    let line_idx = self.scroll_y + (mouse.row - self.last_doc_area.y) as usize;
                    if let Some(rl) = self.layout.lines.get(line_idx)
                        && let Some(img_idx) = rl.image_idx
                    {
                        self.inspecting_image = Some(img_idx);
                    }
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if area.height == 0 || area.width == 0 {
            return;
        }

        let (main_area, search_area) = if self.search_mode {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(1), Constraint::Length(1)])
                .split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };

        let show_toc_now = self.show_toc && !self.doc.toc.is_empty() && main_area.width >= 60;
        let (toc_area, doc_area) = if show_toc_now {
            let toc_w = (main_area.width / 4).clamp(22, 32);
            let chunks = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(toc_w), Constraint::Min(20)])
                .split(main_area);
            (Some(chunks[0]), chunks[1])
        } else {
            (None, main_area)
        };

        self.last_doc_area = doc_area;
        self.last_toc_area = toc_area.unwrap_or_default();

        self.ensure_layout(doc_area.width as usize, theme);

        // Render ToC sidebar
        if let Some(ta) = toc_area {
            self.render_toc(frame, ta, theme);
        }

        // Render document text lines
        let vh = doc_area.height as usize;
        let active_match = self.current_match.and_then(|i| self.matches.get(i)).copied();
        let end = (self.scroll_y + vh).min(self.layout.lines.len());
        let mut visible_lines: Vec<Line> = Vec::with_capacity(vh);

        for line_idx in self.scroll_y..end {
            let rl = &self.layout.lines[line_idx];
            if !self.search_query.is_empty() {
                let is_active_line = active_match.is_some_and(|(l, _, _)| l == line_idx);
                visible_lines.push(highlight_line_in_place(
                    &rl.line,
                    &self.search_query,
                    is_active_line,
                    theme,
                ));
            } else {
                visible_lines.push(rl.line.clone());
            }
        }

        frame.render_widget(
            Paragraph::new(visible_lines).style(theme.base_style()),
            doc_area,
        );

        // Render inline Kitty Graphics / Halfblocks images into their reserved slots
        let slots: Vec<_> = self.layout.image_slots.clone();
        for slot in slots {
            let slot_end = slot.start_line + slot.target_size.height as usize;
            if slot_end <= self.scroll_y || slot.start_line >= self.scroll_y + vh {
                continue;
            }
            if let Some(proto) = self
                .images
                .ensure_inline_protocol(slot.image_idx, slot.target_size)
            {
                let rel_y = (slot.start_line as isize - self.scroll_y as isize)
                    .clamp(i16::MIN as isize, i16::MAX as isize) as i16;
                let pos = SignedPosition::from((slot.x_offset as i16, rel_y));
                frame.render_widget(SlicedImage::new(proto, pos), doc_area);
            }
        }

        // Render search bar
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
                Span::styled(count_info, Style::default().fg(theme.muted).bg(theme.surface)),
            ]);
            frame.render_widget(Paragraph::new(bar).style(theme.surface_style()), sa);
        }

        // Render image inspector modal if active
        if let Some(img_idx) = self.inspecting_image {
            self.render_image_modal(frame, area, img_idx, theme);
        }
    }

    fn render_toc(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let border_style = if self.toc_focused {
            theme.active_border_style()
        } else {
            theme.border_style()
        };
        let title = if self.toc_focused {
            " Outline [Enter] "
        } else {
            " Outline "
        };
        let block = Block::default()
            .title(title)
            .borders(Borders::RIGHT | Borders::TOP | Borders::BOTTOM)
            .border_style(border_style)
            .style(theme.base_style());
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let max_w = inner.width as usize;
        let vh = inner.height as usize;
        let start = if self.toc_selected >= vh {
            self.toc_selected + 1 - vh
        } else {
            0
        };
        self.last_toc_scroll_start = start;

        let mut lines = Vec::new();
        for (idx, item) in self.doc.toc.iter().enumerate().skip(start).take(vh) {
            let indent = "  ".repeat(item.level.saturating_sub(1) as usize);
            let marker = if idx == self.toc_selected { "▸ " } else { "  " };
            let raw = format!("{marker}{indent}{}", item.text);
            let text = truncate_display(&raw, max_w);
            let style = if idx == self.toc_selected {
                if self.toc_focused {
                    theme.selection_style()
                } else {
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.surface_alt)
                        .add_modifier(Modifier::BOLD)
                }
            } else {
                Style::default()
                    .fg(if item.level <= 2 { theme.fg } else { theme.muted })
                    .bg(theme.bg)
            };
            let fill = max_w.saturating_sub(text.width());
            lines.push(Line::from(Span::styled(
                format!("{text}{}", " ".repeat(fill)),
                style,
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), inner);
    }

    fn render_image_modal(&mut self, frame: &mut Frame, area: Rect, img_idx: usize, theme: &Theme) {
        let popup_w = (area.width * 85 / 100).max(30).min(area.width);
        let popup_h = (area.height * 85 / 100).max(12).min(area.height);
        let x = area.x + (area.width.saturating_sub(popup_w)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_h)) / 2;
        let modal = Rect::new(x, y, popup_w, popup_h);

        frame.render_widget(Clear, modal);

        let proto_label = self.images.protocol_label();
        let (title, summary) = match self.images.get(img_idx) {
            Some(entry) => {
                let alt = if entry.alt().is_empty() {
                    entry.url().to_string()
                } else {
                    entry.alt().to_string()
                };
                (
                    format!(
                        " Image {}/{}: {} ",
                        img_idx + 1,
                        self.doc.images.len(),
                        alt
                    ),
                    entry.info_summary(proto_label),
                )
            }
            None => (" Image Inspector ".to_string(), "Not found".to_string()),
        };

        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(theme.active_border_style())
            .style(theme.base_style());
        let inner = block.inner(modal);
        frame.render_widget(block, modal);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(2)])
            .split(inner);

        let img_area = chunks[0];
        let info_area = chunks[1];

        let target = Size::new(img_area.width.max(4), img_area.height.max(2));
        if let Some(proto) = self.images.ensure_modal_protocol(img_idx, target) {
            let psize = proto.size();
            let ox = img_area.width.saturating_sub(psize.width) / 2;
            let oy = img_area.height.saturating_sub(psize.height) / 2;
            frame.render_widget(
                SlicedImage::new(proto, SignedPosition::from((ox as i16, oy as i16))),
                img_area,
            );
        } else {
            let msg = Paragraph::new(format!("\n  {summary}"))
                .style(Style::default().fg(theme.warning).bg(theme.bg))
                .wrap(Wrap { trim: false });
            frame.render_widget(msg, img_area);
        }

        let footer = vec![
            Line::from(Span::styled(
                summary,
                Style::default().fg(theme.fg).bg(theme.surface_alt),
            )),
            Line::from(Span::styled(
                " [n/p] next/prev image  [Esc / i] close",
                Style::default().fg(theme.muted).bg(theme.surface_alt),
            )),
        ];
        frame.render_widget(
            Paragraph::new(footer).style(Style::default().bg(theme.surface_alt)),
            info_area,
        );
    }

    pub fn status_left(&self) -> String {
        let mut parts = Vec::new();
        if let Some(item) = self.doc.toc.get(self.toc_selected) {
            parts.push(format!("§ {}", item.text));
        }
        if !self.search_query.is_empty() {
            parts.push(format!(
                "/{}/ ({}/{})",
                self.search_query,
                self.current_match.map(|i| i + 1).unwrap_or(0),
                self.matches.len()
            ));
        } else if let Some(link) = self.active_link_in_view() {
            parts.push(format!("↗ {link}"));
        }
        if parts.is_empty() {
            format!("{} blocks", self.doc.blocks.len())
        } else {
            parts.join(" • ")
        }
    }

    pub fn status_right(&self) -> String {
        let total = self.layout.lines.len().max(1);
        let pct = if self.max_scroll() == 0 {
            100
        } else {
            (self.scroll_y * 100) / self.max_scroll().max(1)
        };
        let img_tag = if !self.doc.images.is_empty() {
            format!(" • {} img ({})", self.doc.images.len(), self.images.protocol_label())
        } else {
            String::new()
        };
        format!("{pct}% • {}/{total}{img_tag}", self.scroll_y + 1)
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k, ↑ / ↓", "Scroll down / up"),
            ("Ctrl-d / Ctrl-u", "Half-page down / up"),
            ("g / G", "Jump to top / bottom"),
            ("t / Tab", "Toggle / focus Table of Contents"),
            ("W", "Toggle readable (92 cols) / full width"),
            ("y", "Copy focused/nearest fenced code block"),
            ("i", "Inspect nearest inline image larger"),
            ("/, n / N", "Full-text search, next / prev match"),
        ]
    }
}
