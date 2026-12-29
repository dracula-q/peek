//! Archive listing viewer: ZIP / TAR / 7z without full extraction.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::theme::Theme;
use crate::viewers::ViewerAction;

use super::super::action::{DataAction, DataOpen};
use super::super::archive::{ArchiveEntry, ArchiveKind, extract_member, list_archive};

pub struct ArchiveViewer {
    path: PathBuf,
    kind: ArchiveKind,
    entries: Vec<ArchiveEntry>,
    error: Option<String>,
    selected: usize,
    scroll_y: usize,
    last_height: usize,
    search_mode: bool,
    search_query: String,
    pending_open: Option<DataOpen>,
}

impl ArchiveViewer {
    pub fn open(path: PathBuf) -> Self {
        let magic = {
            use std::io::Read;
            let mut buf = [0u8; 512];
            std::fs::File::open(&path)
                .and_then(|mut f| f.read(&mut buf).map(|n| buf[..n].to_vec()))
                .unwrap_or_default()
        };
        let kind = super::super::archive::archive_kind(&path, &magic).unwrap_or(ArchiveKind::Zip);
        let mut viewer = Self {
            path,
            kind,
            entries: Vec::new(),
            error: None,
            selected: 0,
            scroll_y: 0,
            last_height: 20,
            search_mode: false,
            search_query: String::new(),
            pending_open: None,
        };
        viewer.reload_list();
        viewer
    }

    pub fn from_kind(path: PathBuf, kind: ArchiveKind) -> Self {
        let mut viewer = Self {
            path,
            kind,
            entries: Vec::new(),
            error: None,
            selected: 0,
            scroll_y: 0,
            last_height: 20,
            search_mode: false,
            search_query: String::new(),
            pending_open: None,
        };
        viewer.reload_list();
        viewer
    }

    fn reload_list(&mut self) {
        match list_archive(&self.path, self.kind) {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
            }
            Err(err) => {
                self.entries.clear();
                self.error = Some(err);
            }
        }
        self.selected = self
            .selected
            .min(self.visible_indices().len().saturating_sub(1));
    }

    fn visible_indices(&self) -> Vec<usize> {
        if self.search_query.is_empty() {
            return (0..self.entries.len()).collect();
        }
        let needle = self.search_query.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn take_open(&mut self) -> Option<DataOpen> {
        self.pending_open.take()
    }

    pub fn kind(&self) -> ArchiveKind {
        self.kind
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn is_capturing_input(&self) -> bool {
        self.search_mode
    }

    pub fn current_line(&self) -> usize {
        self.selected + 1
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        let vis = self.visible_indices();
        if vis.is_empty() {
            return;
        }
        self.selected = line_1based.saturating_sub(1).min(vis.len() - 1);
        self.ensure_visible();
    }

    fn ensure_visible(&mut self) {
        let vh = self.last_height.max(1);
        if self.selected < self.scroll_y {
            self.scroll_y = self.selected;
        } else if self.selected >= self.scroll_y + vh {
            self.scroll_y = self.selected + 1 - vh;
        }
    }

    fn selected_entry(&self) -> Option<&ArchiveEntry> {
        let vis = self.visible_indices();
        vis.get(self.selected).and_then(|&i| self.entries.get(i))
    }

    fn open_selected(&mut self) -> DataAction {
        let Some(entry) = self.selected_entry().cloned() else {
            return DataAction::Status("no archive member selected".into());
        };
        if entry.is_dir {
            return DataAction::Status("directory member: select a file".into());
        }
        if entry.unsafe_path {
            return DataAction::Status("refusing zip-slip / unsafe member path".into());
        }
        match extract_member(&self.path, self.kind, &entry.name) {
            Ok(bytes) => {
                let open = DataOpen::Bytes {
                    title: entry.name.clone(),
                    bytes,
                    base_dir: self.path.parent().map(Path::to_path_buf),
                };
                self.pending_open = Some(DataOpen::Nested {
                    archive: self.path.clone(),
                    inner: entry.name.clone(),
                });
                DataAction::Open(open)
            }
            Err(err) => DataAction::Status(err),
        }
    }

    pub fn handle_key_data(&mut self, key: KeyEvent) -> DataAction {
        if self.search_mode {
            match key.code {
                KeyCode::Esc => self.search_mode = false,
                KeyCode::Enter => self.search_mode = false,
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.selected = 0;
                }
                KeyCode::Char(c) => {
                    self.search_query.push(c);
                    self.selected = 0;
                }
                _ => {}
            }
            return DataAction::None;
        }

        let vis_len = self.visible_indices().len();
        let max_sel = vis_len.saturating_sub(1);
        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.selected = (self.selected + 1).min(max_sel);
                self.ensure_visible();
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.selected = self.selected.saturating_sub(1);
                self.ensure_visible();
            }
            (KeyCode::Char('g') | KeyCode::Home, KeyModifiers::NONE) => {
                self.selected = 0;
                self.scroll_y = 0;
            }
            (KeyCode::Char('G') | KeyCode::End, _) => {
                self.selected = max_sel;
                self.ensure_visible();
            }
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                self.search_mode = true;
            }
            (KeyCode::Enter, _) | (KeyCode::Char('o'), KeyModifiers::NONE) => {
                return self.open_selected();
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(e) = self.selected_entry() {
                    return DataAction::Copy {
                        label: "archive member".into(),
                        text: e.name.clone(),
                    };
                }
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                self.reload_list();
                return DataAction::Status("archive listing reloaded".into());
            }
            (KeyCode::Esc, _) => {
                self.search_query.clear();
            }
            _ => {}
        }
        DataAction::None
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        self.handle_key_data(key).to_viewer_action()
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        let vis_len = self.visible_indices().len();
        let max_sel = vis_len.saturating_sub(1);
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                self.selected = (self.selected + 3).min(max_sel);
                self.ensure_visible();
            }
            MouseEventKind::ScrollUp => {
                self.selected = self.selected.saturating_sub(3);
                self.ensure_visible();
            }
            MouseEventKind::Down(_) => {
                if mouse.row >= area.y && mouse.row < area.y + area.height {
                    let clicked = self.scroll_y + (mouse.row - area.y) as usize;
                    if clicked <= max_sel {
                        if self.selected == clicked {
                            return self.open_selected().to_viewer_action();
                        }
                        self.selected = clicked;
                    }
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if area.height < 2 || area.width < 10 {
            return;
        }
        self.last_height = area.height.saturating_sub(1) as usize;
        if let Some(err) = &self.error {
            frame.render_widget(
                Paragraph::new(err.as_str()).style(Style::default().fg(theme.error).bg(theme.bg)),
                area,
            );
            return;
        }
        let vis = self.visible_indices();
        let mut lines = Vec::new();
        let header = if self.search_mode || !self.search_query.is_empty() {
            format!(
                " {}  {} members  /{} ",
                self.kind.label(),
                self.entries.len(),
                self.search_query
            )
        } else {
            format!(
                " {}  {} members   Enter open  / search  y copy name",
                self.kind.label(),
                self.entries.len()
            )
        };
        lines.push(Line::from(Span::styled(
            header,
            Style::default()
                .fg(theme.accent)
                .bg(theme.surface)
                .add_modifier(Modifier::BOLD),
        )));
        let vh = self.last_height;
        let end = (self.scroll_y + vh).min(vis.len());
        for vis_idx in self.scroll_y..end {
            let entry = &self.entries[vis[vis_idx]];
            let mark = if entry.unsafe_path {
                "!"
            } else if entry.is_dir {
                "d"
            } else {
                " "
            };
            let sel = vis_idx == self.selected;
            let bg = if sel { theme.selection_bg } else { theme.bg };
            let fg = if sel { theme.selection_fg } else { theme.fg };
            let packed = entry
                .packed
                .map(|p| format!("  ({p} packed)"))
                .unwrap_or_default();
            lines.push(Line::from(Span::styled(
                format!(" {mark} {:>10}  {}{packed}", entry.size, entry.name),
                Style::default().fg(fg).bg(bg),
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        if let Some(err) = &self.error {
            return format!("{} error: {err}", self.kind.label());
        }
        format!(
            "{} • {} members • {}",
            self.kind.label(),
            self.entries.len(),
            self.path.display()
        )
    }

    pub fn status_right(&self) -> String {
        format!(
            "{}/{}",
            self.selected + 1,
            self.visible_indices().len().max(1)
        )
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k", "Move selection"),
            ("Enter / o", "Open nested file in Peek (no full unpack)"),
            ("/", "Filter member names"),
            ("y", "Copy member path"),
            ("r", "Reload listing"),
        ]
    }
}
