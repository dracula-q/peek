//! Overlay panel for interactive JSON/YAML/TOML/CSV transforms.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::theme::Theme;
use crate::viewers::ViewerAction;

use super::super::pathutil::{sanitize_save_name, write_new_regular_file};
use super::super::transform::{
    SourceFormat, TargetFormat, convert, default_save_name, targets_for,
};

pub struct TransformPanel {
    source: String,
    src_fmt: SourceFormat,
    title: String,
    base_dir: Option<PathBuf>,
    targets: Vec<TargetFormat>,
    idx: usize,
    preview: String,
    error: Option<String>,
    scroll: usize,
    save_mode: bool,
    save_name: String,
}

impl TransformPanel {
    pub fn open(
        source: String,
        src_fmt: SourceFormat,
        title: String,
        base_dir: Option<PathBuf>,
    ) -> Self {
        let targets = targets_for(src_fmt);
        let mut panel = Self {
            source,
            src_fmt,
            title,
            base_dir,
            targets,
            idx: 0,
            preview: String::new(),
            error: None,
            scroll: 0,
            save_mode: false,
            save_name: String::new(),
        };
        panel.recompute();
        panel
    }

    fn current_target(&self) -> TargetFormat {
        self.targets
            .get(self.idx)
            .copied()
            .unwrap_or(TargetFormat::JsonPretty)
    }

    fn recompute(&mut self) {
        match convert(&self.source, self.src_fmt, self.current_target()) {
            Ok(text) => {
                self.preview = text;
                self.error = None;
            }
            Err(err) => {
                self.preview.clear();
                self.error = Some(err);
            }
        }
        self.scroll = 0;
    }

    pub fn is_capturing_input(&self) -> bool {
        true
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> ViewerAction {
        if self.save_mode {
            match key.code {
                KeyCode::Esc => {
                    self.save_mode = false;
                }
                KeyCode::Enter => {
                    return self.save_now();
                }
                KeyCode::Backspace => {
                    self.save_name.pop();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.save_name.push(c);
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) | (KeyCode::Char('q'), KeyModifiers::NONE) => {
                ViewerAction::Status("transform closed".into())
            }
            (KeyCode::Tab, _)
            | (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE)
            | (KeyCode::Char('n'), KeyModifiers::NONE) => {
                if !self.targets.is_empty() {
                    self.idx = (self.idx + 1) % self.targets.len();
                    self.recompute();
                }
                ViewerAction::None
            }
            (KeyCode::BackTab, _) | (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                if !self.targets.is_empty() {
                    self.idx = (self.idx + self.targets.len() - 1) % self.targets.len();
                    self.recompute();
                }
                ViewerAction::None
            }
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.scroll = self.scroll.saturating_add(1);
                ViewerAction::None
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.scroll = self.scroll.saturating_sub(1);
                ViewerAction::None
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(err) = &self.error {
                    ViewerAction::Status(err.clone())
                } else {
                    ViewerAction::Copy {
                        label: format!("transform {}", self.current_target().label()),
                        text: self.preview.clone(),
                    }
                }
            }
            (KeyCode::Char('s'), KeyModifiers::NONE) => {
                self.save_mode = true;
                self.save_name = default_save_name(&self.title, self.current_target());
                ViewerAction::None
            }
            _ => ViewerAction::None,
        }
    }

    fn save_now(&mut self) -> ViewerAction {
        self.save_mode = false;
        if self.error.is_some() {
            return ViewerAction::Status("cannot save: transform error".into());
        }
        let name = match sanitize_save_name(&self.save_name) {
            Ok(n) => n,
            Err(e) => return ViewerAction::Status(e),
        };
        let dir = self
            .base_dir
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let path = dir.join(&name);
        match write_new_regular_file(&path, self.preview.as_bytes()) {
            Ok(()) => ViewerAction::Status(format!("saved {}", path.display())),
            Err(e) => ViewerAction::Status(e),
        }
    }

    pub fn wants_close(action: &ViewerAction) -> bool {
        matches!(action, ViewerAction::Status(s) if s == "transform closed")
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let popup_w = area.width.saturating_sub(4).max(20).min(area.width);
        let popup_h = area.height.saturating_sub(2).max(8).min(area.height);
        let x = area.x + (area.width.saturating_sub(popup_w)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_h)) / 2;
        let modal = Rect::new(x, y, popup_w, popup_h);
        frame.render_widget(Clear, modal);

        let title = format!(
            " Transform {} → {}  [Tab] format  [y] copy  [s] save  [Esc] close ",
            self.src_fmt.label(),
            self.current_target().label()
        );
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(theme.active_border_style())
            .style(theme.base_style());
        let inner = block.inner(modal);
        frame.render_widget(block, modal);

        if self.save_mode {
            let line = Line::from(vec![
                Span::styled(" Save as: ", Style::default().fg(theme.accent).bg(theme.bg)),
                Span::styled(
                    format!("{}█", self.save_name),
                    Style::default().fg(theme.fg).bg(theme.bg),
                ),
            ]);
            frame.render_widget(Paragraph::new(line).style(theme.base_style()), inner);
            return;
        }

        if let Some(err) = &self.error {
            frame.render_widget(
                Paragraph::new(err.as_str())
                    .style(Style::default().fg(theme.error).bg(theme.bg))
                    .wrap(Wrap { trim: false }),
                inner,
            );
            return;
        }

        let lines: Vec<Line> = self
            .preview
            .lines()
            .skip(self.scroll)
            .take(inner.height as usize)
            .map(|l| {
                Line::from(Span::styled(
                    l.to_string(),
                    Style::default().fg(theme.fg).bg(theme.bg),
                ))
            })
            .collect();
        let hint = Line::from(Span::styled(
            format!(
                "{}  ({} lines)",
                self.current_target().label(),
                self.preview.lines().count()
            ),
            Style::default()
                .fg(theme.muted)
                .bg(theme.bg)
                .add_modifier(Modifier::ITALIC),
        ));
        let mut all = vec![hint];
        all.extend(lines);
        frame.render_widget(Paragraph::new(all).style(theme.base_style()), inner);
    }
}

pub fn source_title(path: Option<&Path>, fallback: &str) -> String {
    path.and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or(fallback)
        .to_string()
}
