//! `.env` viewer with secret masking.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::theme::Theme;
use crate::viewers::ViewerAction;

use super::super::envfile::{EnvEntry, display_value, parse_env};

pub struct EnvViewer {
    entries: Vec<EnvEntry>,
    error: Option<String>,
    selected: usize,
    scroll_y: usize,
    last_height: usize,
    reveal_all: bool,
    revealed: Vec<bool>,
}

impl EnvViewer {
    pub fn new(content: &str) -> Self {
        match parse_env(content) {
            Ok(entries) => {
                let n = entries.len();
                Self {
                    entries,
                    error: None,
                    selected: 0,
                    scroll_y: 0,
                    last_height: 20,
                    reveal_all: false,
                    revealed: vec![false; n],
                }
            }
            Err(err) => Self {
                entries: Vec::new(),
                error: Some(err),
                selected: 0,
                scroll_y: 0,
                last_height: 20,
                reveal_all: false,
                revealed: Vec::new(),
            },
        }
    }

    pub fn reload(&mut self, content: &str) {
        *self = Self::new(content);
    }

    fn is_revealed(&self, idx: usize) -> bool {
        self.reveal_all || self.revealed.get(idx).copied().unwrap_or(false)
    }

    pub fn is_capturing_input(&self) -> bool {
        false
    }

    pub fn current_line(&self) -> usize {
        self.entries
            .get(self.selected)
            .map(|e| e.line_no)
            .unwrap_or(1)
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        if let Some(pos) = self.entries.iter().position(|e| e.line_no >= line_1based) {
            self.selected = pos;
            self.ensure_visible();
        }
    }

    fn ensure_visible(&mut self) {
        let vh = self.last_height.max(1);
        if self.selected < self.scroll_y {
            self.scroll_y = self.selected;
        } else if self.selected >= self.scroll_y + vh {
            self.scroll_y = self.selected + 1 - vh;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        let max = self.entries.len().saturating_sub(1);
        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.selected = (self.selected + 1).min(max);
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
                self.selected = max;
                self.ensure_visible();
            }
            (KeyCode::Char('v'), KeyModifiers::NONE) => {
                if let Some(flag) = self.revealed.get_mut(self.selected) {
                    *flag = !*flag;
                }
            }
            (KeyCode::Char('V'), _) => {
                self.reveal_all = !self.reveal_all;
                return ViewerAction::Status(if self.reveal_all {
                    "secrets revealed".into()
                } else {
                    "secrets masked".into()
                });
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(e) = self.entries.get(self.selected)
                    && let Some(k) = &e.key
                {
                    return ViewerAction::Copy {
                        label: "env key".into(),
                        text: k.clone(),
                    };
                }
            }
            (KeyCode::Char('Y'), _) => {
                if let Some(e) = self.entries.get(self.selected) {
                    let shown = display_value(e, self.is_revealed(self.selected));
                    return ViewerAction::Copy {
                        label: "env value".into(),
                        text: shown,
                    };
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        let max = self.entries.len().saturating_sub(1);
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                self.selected = (self.selected + 3).min(max);
                self.ensure_visible();
            }
            MouseEventKind::ScrollUp => {
                self.selected = self.selected.saturating_sub(3);
                self.ensure_visible();
            }
            MouseEventKind::Down(_) => {
                if mouse.row >= area.y && mouse.row < area.y + area.height {
                    let clicked = self.scroll_y + (mouse.row - area.y) as usize;
                    if clicked <= max {
                        self.selected = clicked;
                    }
                }
            }
            _ => {}
        }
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
        let mut lines = Vec::new();
        let end = (self.scroll_y + area.height as usize).min(self.entries.len());
        for i in self.scroll_y..end {
            let e = &self.entries[i];
            let sel = i == self.selected;
            let bg = if sel { theme.selection_bg } else { theme.bg };
            if e.comment || e.key.is_none() {
                lines.push(Line::from(Span::styled(
                    e.raw.clone(),
                    Style::default().fg(theme.muted).bg(bg),
                )));
                continue;
            }
            let key = e.key.as_deref().unwrap_or("");
            let val = display_value(e, self.is_revealed(i));
            let val_style = if e.secret && !self.is_revealed(i) {
                Style::default()
                    .fg(theme.warning)
                    .bg(bg)
                    .add_modifier(Modifier::ITALIC)
            } else {
                Style::default().fg(theme.string).bg(bg)
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{key}="),
                    Style::default()
                        .fg(if sel { theme.selection_fg } else { theme.key })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(val, val_style),
            ]));
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), area);
    }

    pub fn status_left(&self) -> String {
        let secrets = self.entries.iter().filter(|e| e.secret).count();
        format!(
            "ENV • {} lines • {secrets} masked secrets • v reveal  V all",
            self.entries.len()
        )
    }

    pub fn status_right(&self) -> String {
        format!("{}/{}", self.selected + 1, self.entries.len().max(1))
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k", "Move selection"),
            ("v", "Reveal / mask selected secret"),
            ("V", "Reveal / mask all secrets"),
            ("y / Y", "Copy key / displayed value"),
        ]
    }

    pub fn masked_preview(&self) -> String {
        self.entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                if let Some(k) = &e.key {
                    format!("{k}={}", display_value(e, self.is_revealed(i)))
                } else {
                    e.raw.clone()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
