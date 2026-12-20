use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::clipboard::copy_to_clipboard;
use crate::theme::{Theme, ThemeName};
use crate::viewers::editor::EditorOutcome;
use crate::viewers::{DocumentTab, ViewerAction};
use crate::watcher::FileWatcher;

const TOAST_TTL: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalEditRequest {
    pub tab_idx: usize,
    pub path: PathBuf,
    pub line: usize,
}

pub struct App {
    pub tabs: Vec<DocumentTab>,
    pub active_tab: usize,
    pub theme: Theme,
    pub watcher: FileWatcher,
    pub show_help: bool,
    pub should_quit: bool,
    pub pending_external_edit: Option<ExternalEditRequest>,
    toast: Option<(String, Instant)>,
    tab_hitboxes: Vec<(u16, u16, usize)>, // (x_start, x_end, tab_idx)
    last_tab_bar_y: u16,
    last_content_area: Rect,
}

impl App {
    pub fn new(tabs: Vec<DocumentTab>, theme_name: ThemeName, watch_enabled: bool) -> Self {
        let paths: Vec<PathBuf> = tabs.iter().filter_map(|t| t.path.clone()).collect();
        let watcher = FileWatcher::new(&paths, watch_enabled);
        Self {
            tabs,
            active_tab: 0,
            theme: Theme::from_name(theme_name),
            watcher,
            show_help: false,
            should_quit: false,
            pending_external_edit: None,
            toast: None,
            tab_hitboxes: Vec::new(),
            last_tab_bar_y: 0,
            last_content_area: Rect::default(),
        }
    }

    pub fn active_tab(&self) -> Option<&DocumentTab> {
        self.tabs.get(self.active_tab)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut DocumentTab> {
        self.tabs.get_mut(self.active_tab)
    }

    pub fn flash_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    pub fn current_toast(&self) -> Option<&str> {
        self.toast.as_ref().and_then(|(msg, ts)| {
            if ts.elapsed() < TOAST_TTL {
                Some(msg.as_str())
            } else {
                None
            }
        })
    }

    pub fn tick(&mut self) {
        if let Some((_, ts)) = &self.toast
            && ts.elapsed() >= TOAST_TTL
        {
            self.toast = None;
        }
        let changed = self.watcher.poll_reloads();
        if !changed.is_empty() {
            self.reload_paths(&changed);
        }
    }

    pub fn reload_paths(&mut self, changed_paths: &[PathBuf]) {
        let mut reloaded_names = Vec::new();
        for tab in &mut self.tabs {
            let Some(tab_path) = tab.path.clone() else {
                continue;
            };
            if changed_paths
                .iter()
                .any(|p| FileWatcher::matches_path(&tab_path, p))
                && tab.reload_from_disk()
            {
                reloaded_names.push(tab.title.clone());
            }
        }
        if !reloaded_names.is_empty() {
            self.flash_toast(format!("[reloaded {}]", reloaded_names.join(", ")));
        }
    }

    pub fn finish_external_edit(&mut self, tab_idx: usize, err: Option<String>) {
        if let Some(msg) = err {
            self.flash_toast(msg);
            return;
        }
        if let Some(tab) = self.tabs.get_mut(tab_idx) {
            let title = tab.title.clone();
            if tab.reload_from_disk() {
                self.flash_toast(format!("[edited & reloaded {title}]"));
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        // Ctrl+C always quits cleanly
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }

        if self.show_help {
            match key.code {
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Enter => {
                    self.show_help = false;
                }
                _ => {}
            }
            return;
        }

        // If active tab is currently in built-in inline edit mode, route all keys to the editor
        if self.active_tab().is_some_and(DocumentTab::is_editing) {
            let outcome = if let Some(tab) = self.active_tab_mut()
                && let Some(editor) = tab.editor.as_mut()
            {
                editor.handle_key(key)
            } else {
                EditorOutcome::Continue
            };

            match outcome {
                EditorOutcome::Continue => {}
                EditorOutcome::Save {
                    content,
                    exit_after,
                } => {
                    let res = self
                        .active_tab_mut()
                        .map(|t| t.apply_saved_text(content))
                        .unwrap_or_else(|| Err("No active tab".to_string()));
                    match res {
                        Ok(msg) => {
                            if exit_after
                                && let Some(tab) = self.active_tab_mut()
                            {
                                tab.editor = None;
                            }
                            self.flash_toast(msg);
                        }
                        Err(err) => self.flash_toast(err),
                    }
                }
                EditorOutcome::Exit { discarded } => {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.editor = None;
                    }
                    if discarded {
                        self.flash_toast("Discarded unsaved edits");
                    } else {
                        self.flash_toast("Returned to viewer");
                    }
                }
            }
            return;
        }

        let capturing = self
            .active_tab()
            .is_some_and(|t| t.viewer.is_capturing_input());

        if !capturing {
            // Ctrl-e enters built-in inline editor
            if key.code == KeyCode::Char('e') && key.modifiers.contains(KeyModifiers::CONTROL) {
                let res = self
                    .active_tab_mut()
                    .map(DocumentTab::enter_edit_mode)
                    .unwrap_or_else(|| Err("No active tab".to_string()));
                match res {
                    Ok(()) => self.flash_toast("Inline edit mode ([Ctrl-s] save, [Esc] view)"),
                    Err(msg) => self.flash_toast(msg),
                }
                return;
            }

            // Alt+1..9 always switches tabs across every viewer
            if key.modifiers.contains(KeyModifiers::ALT)
                && let KeyCode::Char(c @ '1'..='9') = key.code
            {
                let idx = (c as u8 - b'1') as usize;
                if idx < self.tabs.len() {
                    self.active_tab = idx;
                }
                return;
            }

            match (key.code, key.modifiers) {
                (KeyCode::Char('q'), KeyModifiers::NONE) => {
                    self.should_quit = true;
                    return;
                }
                (KeyCode::Char('e'), KeyModifiers::NONE) => {
                    if let Some(tab) = self.active_tab() {
                        if tab.viewer.is_image() {
                            self.flash_toast("Cannot edit binary image in text editor");
                        } else if let Some(path) = tab.path.clone() {
                            let line = tab.viewer.current_line();
                            self.pending_external_edit = Some(ExternalEditRequest {
                                tab_idx: self.active_tab,
                                path,
                                line,
                            });
                        } else {
                            // Stdin tab: fall back seamlessly to built-in inline editor!
                            let _ = self.active_tab_mut().map(DocumentTab::enter_edit_mode);
                            self.flash_toast("Inline edit mode (stdin has no file on disk)");
                        }
                    }
                    return;
                }
                (KeyCode::Char('?'), _) => {
                    self.show_help = true;
                    return;
                }
                (KeyCode::Char('T'), _) => {
                    let next = self.theme.name.next();
                    self.theme = Theme::from_name(next);
                    self.flash_toast(format!("Theme: {}", next.label()));
                    return;
                }
                (KeyCode::Char('w'), KeyModifiers::NONE) => {
                    if self.watcher.has_watched_files() {
                        let on = self.watcher.toggle();
                        self.flash_toast(if on {
                            "Live reload: ON"
                        } else {
                            "Live reload: OFF"
                        });
                    } else {
                        self.flash_toast("Live reload unavailable for stdin");
                    }
                    return;
                }
                (KeyCode::Char('['), KeyModifiers::NONE) => {
                    if self.tabs.len() > 1 {
                        self.active_tab = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                    }
                    return;
                }
                (KeyCode::Char(']'), KeyModifiers::NONE) => {
                    if self.tabs.len() > 1 {
                        self.active_tab = (self.active_tab + 1) % self.tabs.len();
                    }
                    return;
                }
                (KeyCode::Char(c @ '1'..='9'), KeyModifiers::NONE) => {
                    let is_tree = self.active_tab().is_some_and(|t| t.viewer.is_tree());
                    if !is_tree && self.tabs.len() > 1 {
                        let idx = (c as u8 - b'1') as usize;
                        if idx < self.tabs.len() {
                            self.active_tab = idx;
                        }
                        return;
                    }
                }
                _ => {}
            }
        }

        let theme = self.theme.clone();
        let action = if let Some(tab) = self.active_tab_mut() {
            tab.viewer.handle_key(key, &theme)
        } else {
            ViewerAction::None
        };
        self.apply_action(action);
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        if self.show_help {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.show_help = false;
            }
            return;
        }

        // Click on tab bar switches active tab
        if matches!(mouse.kind, MouseEventKind::Down(_))
            && mouse.row == self.last_tab_bar_y
            && self.tabs.len() > 1
        {
            for &(x0, x1, idx) in &self.tab_hitboxes {
                if mouse.column >= x0 && mouse.column < x1 && idx < self.tabs.len() {
                    self.active_tab = idx;
                    return;
                }
            }
        }

        let content_area = self.last_content_area;
        if let Some(tab) = self.active_tab_mut()
            && let Some(editor) = tab.editor.as_mut()
        {
            editor.handle_mouse(mouse, content_area);
            return;
        }
        let action = if let Some(tab) = self.active_tab_mut() {
            tab.viewer.handle_mouse(mouse, content_area)
        } else {
            ViewerAction::None
        };
        self.apply_action(action);
    }

    fn apply_action(&mut self, action: ViewerAction) {
        match action {
            ViewerAction::None => {}
            ViewerAction::Status(msg) => self.flash_toast(msg),
            ViewerAction::Copy { label, text } => match copy_to_clipboard(&text) {
                Ok(backend) => {
                    self.flash_toast(format!("Copied {label} ({})", backend.label()));
                }
                Err(err) => {
                    self.flash_toast(format!("Clipboard failed: {err}"));
                }
            },
        }
    }

    pub fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();
        if area.height < 3 || area.width < 12 {
            return;
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
            ])
            .split(area);

        let top_area = chunks[0];
        let content_area = chunks[1];
        let status_area = chunks[2];

        self.last_tab_bar_y = top_area.y;
        self.last_content_area = content_area;

        self.render_top_bar(frame, top_area);

        let theme = self.theme.clone();
        if let Some(tab) = self.active_tab_mut() {
            let file_backed = tab.path.is_some();
            if let Some(editor) = tab.editor.as_mut() {
                editor.render(frame, content_area, &theme, file_backed);
            } else {
                tab.viewer.render(frame, content_area, &theme);
            }
        }

        self.render_status_bar(frame, status_area);

        if self.show_help {
            self.render_help_overlay(frame, area);
        }
    }

    fn render_top_bar(&mut self, frame: &mut Frame, area: Rect) {
        let theme = &self.theme;
        self.tab_hitboxes.clear();

        let mut spans: Vec<Span> = Vec::new();
        let brand = " PEEK ";
        spans.push(Span::styled(
            brand,
            Style::default()
                .fg(theme.selection_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ));
        let mut cursor_x = area.x + brand.width() as u16;

        for (idx, tab) in self.tabs.iter().enumerate() {
            let is_active = idx == self.active_tab;
            let num_prefix = if self.tabs.len() > 1 {
                format!("{}:", idx + 1)
            } else {
                String::new()
            };
            let dirty_dot = if tab.is_dirty() { "●" } else { "" };
            let label = format!(" {num_prefix}{}{dirty_dot} [{}] ", tab.title, tab.badge());
            let w = label.width() as u16;
            self.tab_hitboxes.push((cursor_x, cursor_x.saturating_add(w), idx));
            cursor_x = cursor_x.saturating_add(w);

            let style = if is_active {
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.muted).bg(theme.surface)
            };
            spans.push(Span::styled(label, style));
            if idx + 1 < self.tabs.len() {
                spans.push(Span::styled("│", Style::default().fg(theme.border).bg(theme.surface)));
                cursor_x = cursor_x.saturating_add(1);
            }
        }

        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(theme.surface_style()),
            area,
        );
    }

    fn render_status_bar(&self, frame: &mut Frame, area: Rect) {
        let theme = &self.theme;
        let (fmt_label, left_info, right_info) = match self.active_tab() {
            Some(tab) => {
                let badge = tab.badge();
                if let Some(editor) = &tab.editor {
                    (badge, editor.status_left(), editor.status_right())
                } else {
                    (badge, tab.viewer.status_left(), tab.viewer.status_right())
                }
            }
            None => ("-".to_string(), String::new(), String::new()),
        };

        let watch_badge = if !self.watcher.has_watched_files() {
            "stdin"
        } else if self.watcher.enabled {
            "● watch"
        } else {
            "○ watch"
        };

        let toast_text = self.current_toast().map(|t| format!("  {t}")).unwrap_or_default();

        let left_badge = format!(" {fmt_label} ");
        let left_body = format!(" {left_info}");
        let right_text = format!(
            "{right_info} │ {watch_badge} │ {} │ [?] help ",
            theme.name.label()
        );

        let left_w = left_badge.width() + left_body.width() + toast_text.width();
        let right_w = right_text.width();
        let pad = (area.width as usize).saturating_sub(left_w + right_w);

        let mut spans = vec![
            Span::styled(
                left_badge,
                Style::default()
                    .fg(theme.selection_fg)
                    .bg(theme.accent_secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(left_body, Style::default().fg(theme.fg).bg(theme.surface)),
        ];

        if !toast_text.is_empty() {
            spans.push(Span::styled(
                toast_text,
                Style::default()
                    .fg(theme.success)
                    .bg(theme.surface)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        spans.push(Span::styled(
            " ".repeat(pad),
            Style::default().bg(theme.surface),
        ));
        spans.push(Span::styled(
            right_text,
            Style::default().fg(theme.muted).bg(theme.surface),
        ));

        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(theme.surface_style()),
            area,
        );
    }

    fn render_help_overlay(&self, frame: &mut Frame, area: Rect) {
        let theme = &self.theme;
        let fmt_label = self
            .active_tab()
            .map(DocumentTab::badge)
            .unwrap_or_else(|| "FILE".to_string());
        let viewer_keys = self
            .active_tab()
            .map(|t| t.viewer.help_bindings())
            .unwrap_or_default();

        let global_keys: Vec<(&str, &str)> = vec![
            ("q / Ctrl-c", "Quit peek"),
            ("?", "Toggle this help overlay"),
            ("e / Ctrl-e", "Edit in $EDITOR (at line) / Built-in inline editor"),
            ("T", "Cycle theme (kitty / catppuccin / tokyo / light)"),
            ("w", "Toggle live-reload file watching"),
            ("[ / ], Alt-1..9", "Switch between open file tabs"),
            ("1 .. 9", "Switch tabs (or fold depth 1..9 in JSON/YAML/TOML)"),
            ("Mouse", "Scroll wheel, click tabs/ToC/CSV headers/tree nodes"),
        ];

        let mut lines = vec![
            Line::from(Span::styled(
                format!(" {fmt_label} Viewer Keys"),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::default(),
        ];

        for (k, desc) in viewer_keys {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {k:<18}"),
                    Style::default()
                        .fg(theme.accent_secondary)
                        .bg(theme.bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(desc, Style::default().fg(theme.fg).bg(theme.bg)),
            ]));
        }

        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            " Global Keys",
            Style::default()
                .fg(theme.accent)
                .bg(theme.bg)
                .add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::default());

        for (k, desc) in global_keys {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {k:<18}"),
                    Style::default()
                        .fg(theme.info)
                        .bg(theme.bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(desc, Style::default().fg(theme.fg).bg(theme.bg)),
            ]));
        }

        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            "  Press Esc, ?, or Enter to close",
            Style::default().fg(theme.muted).bg(theme.bg),
        )));

        let popup_w = 72u16
            .min(area.width.saturating_sub(4))
            .max(34)
            .min(area.width);
        let popup_h = (lines.len().min(u16::MAX as usize) as u16)
            .saturating_add(2)
            .min(area.height.saturating_sub(2))
            .max(10)
            .min(area.height);
        let x = area.x + (area.width.saturating_sub(popup_w)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_h)) / 2;
        let modal = Rect::new(x, y, popup_w, popup_h);

        frame.render_widget(Clear, modal);
        let block = Block::default()
            .title(format!(" PEEK Help ({fmt_label}) "))
            .borders(Borders::ALL)
            .border_style(theme.active_border_style())
            .style(theme.base_style());
        let inner = block.inner(modal);
        frame.render_widget(block, modal);
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), inner);
    }
}
