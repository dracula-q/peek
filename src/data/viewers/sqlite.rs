//! Read-only SQLite browser: tables, schema, paged rows, SQL prompt.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::theme::Theme;
use crate::viewers::ViewerAction;

use super::super::limits::SQLITE_PAGE_ROWS;
use super::super::sqlite::{
    QueryResult, SqliteColumn, SqliteObject, exec_readonly, list_objects, sqlite3_available,
    table_count, table_info, table_page,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pane {
    Tables,
    Schema,
    Rows,
}

pub struct SqliteViewer {
    path: PathBuf,
    error: Option<String>,
    objects: Vec<SqliteObject>,
    selected_obj: usize,
    schema: Vec<SqliteColumn>,
    result: QueryResult,
    page: usize,
    total_rows: u64,
    pane: Pane,
    row_sel: usize,
    scroll_y: usize,
    sql_mode: bool,
    sql_query: String,
    last_sql: Option<String>,
}

impl SqliteViewer {
    pub fn open(path: PathBuf) -> Self {
        let mut viewer = Self {
            path,
            error: None,
            objects: Vec::new(),
            selected_obj: 0,
            schema: Vec::new(),
            result: QueryResult::default(),
            page: 0,
            total_rows: 0,
            pane: Pane::Tables,
            row_sel: 0,
            scroll_y: 0,
            sql_mode: false,
            sql_query: String::new(),
            last_sql: None,
        };
        viewer.reload();
        viewer
    }

    fn reload(&mut self) {
        if !sqlite3_available() {
            self.error = Some(
                "sqlite3 is not installed (optional). Install sqlite3 to browse databases.".into(),
            );
            return;
        }
        match list_objects(&self.path) {
            Ok(objs) => {
                self.objects = objs;
                self.error = None;
                if !self.objects.is_empty() {
                    self.load_selected_table();
                }
            }
            Err(err) => {
                self.error = Some(err);
            }
        }
    }

    fn load_selected_table(&mut self) {
        let Some(obj) = self.objects.get(self.selected_obj) else {
            return;
        };
        let name = obj.name.clone();
        match table_info(&self.path, &name) {
            Ok(cols) => self.schema = cols,
            Err(err) => {
                self.error = Some(err);
                return;
            }
        }
        self.total_rows = table_count(&self.path, &name).unwrap_or(0);
        self.page = 0;
        match table_page(&self.path, &name, self.page) {
            Ok(res) => {
                self.result = res;
                self.last_sql = None;
                self.row_sel = 0;
                self.scroll_y = 0;
            }
            Err(err) => self.error = Some(err),
        }
    }

    fn load_page(&mut self) {
        if let Some(sql) = &self.last_sql {
            match exec_readonly(&self.path, sql) {
                Ok(res) => self.result = res,
                Err(err) => self.error = Some(err),
            }
            return;
        }
        let Some(obj) = self.objects.get(self.selected_obj) else {
            return;
        };
        match table_page(&self.path, &obj.name, self.page) {
            Ok(res) => {
                self.result = res;
                self.row_sel = 0;
                self.scroll_y = 0;
            }
            Err(err) => self.error = Some(err),
        }
    }

    pub fn is_capturing_input(&self) -> bool {
        self.sql_mode
    }

    pub fn current_line(&self) -> usize {
        self.row_sel + 1
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        self.row_sel = line_1based
            .saturating_sub(1)
            .min(self.result.rows.len().saturating_sub(1));
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if self.sql_mode {
            match key.code {
                KeyCode::Esc => self.sql_mode = false,
                KeyCode::Enter => {
                    self.sql_mode = false;
                    match exec_readonly(&self.path, &self.sql_query) {
                        Ok(res) => {
                            self.result = res;
                            self.last_sql = Some(self.sql_query.clone());
                            self.pane = Pane::Rows;
                            self.error = None;
                            return ViewerAction::Status("SQL ok (read-only, row cap)".into());
                        }
                        Err(err) => {
                            self.error = Some(err.clone());
                            return ViewerAction::Status(err);
                        }
                    }
                }
                KeyCode::Backspace => {
                    self.sql_query.pop();
                }
                KeyCode::Char(c) => self.sql_query.push(c),
                _ => {}
            }
            return ViewerAction::None;
        }

        match (key.code, key.modifiers) {
            (KeyCode::Tab, _) | (KeyCode::Char(']'), KeyModifiers::NONE) => {
                self.pane = match self.pane {
                    Pane::Tables => Pane::Schema,
                    Pane::Schema => Pane::Rows,
                    Pane::Rows => Pane::Tables,
                };
            }
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                self.pane = Pane::Tables;
            }
            (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE) => {
                self.pane = Pane::Rows;
            }
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => match self.pane {
                Pane::Tables => {
                    let max = self.objects.len().saturating_sub(1);
                    self.selected_obj = (self.selected_obj + 1).min(max);
                }
                Pane::Rows => {
                    let max = self.result.rows.len().saturating_sub(1);
                    self.row_sel = (self.row_sel + 1).min(max);
                    if self.row_sel < self.scroll_y {
                        self.scroll_y = self.row_sel;
                    }
                }
                Pane::Schema => {}
            },
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => match self.pane {
                Pane::Tables => {
                    self.selected_obj = self.selected_obj.saturating_sub(1);
                }
                Pane::Rows => {
                    self.row_sel = self.row_sel.saturating_sub(1);
                    if self.row_sel < self.scroll_y {
                        self.scroll_y = self.row_sel;
                    }
                }
                Pane::Schema => {}
            },
            (KeyCode::Enter, _) => {
                if self.pane == Pane::Tables {
                    self.load_selected_table();
                    self.pane = Pane::Rows;
                }
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                if self.last_sql.is_none() {
                    self.page = self.page.saturating_add(1);
                    self.load_page();
                }
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                if self.last_sql.is_none() && self.page > 0 {
                    self.page -= 1;
                    self.load_page();
                }
            }
            (KeyCode::Char(':'), _) => {
                self.sql_mode = true;
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                self.reload();
                return ViewerAction::Status("SQLite reloaded".into());
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(row) = self.result.rows.get(self.row_sel) {
                    return ViewerAction::Copy {
                        label: "sqlite row".into(),
                        text: row.join("\t"),
                    };
                }
            }
            (KeyCode::Esc, _) => {
                self.last_sql = None;
                self.load_selected_table();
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
        if let Some(err) = &self.error
            && self.objects.is_empty()
        {
            frame.render_widget(
                Paragraph::new(err.as_str()).style(Style::default().fg(theme.error).bg(theme.bg)),
                area,
            );
            return;
        }

        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(28), Constraint::Percentage(72)])
            .split(area);
        let left = chunks[0];
        let right = chunks[1];

        let mut left_lines = vec![Line::from(Span::styled(
            " Tables ",
            Style::default()
                .fg(theme.accent)
                .bg(theme.surface)
                .add_modifier(Modifier::BOLD),
        ))];
        for (i, obj) in self.objects.iter().enumerate() {
            let sel = i == self.selected_obj;
            let bg = if sel && self.pane == Pane::Tables {
                theme.selection_bg
            } else {
                theme.bg
            };
            left_lines.push(Line::from(Span::styled(
                format!(
                    " {} {}",
                    if obj.kind == "view" { "v" } else { "t" },
                    obj.name
                ),
                Style::default()
                    .fg(if sel { theme.selection_fg } else { theme.fg })
                    .bg(bg),
            )));
        }
        frame.render_widget(Paragraph::new(left_lines).style(theme.base_style()), left);

        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length((self.schema.len() as u16 + 2).clamp(3, 8)),
                Constraint::Min(3),
                Constraint::Length(if self.sql_mode { 1 } else { 0 }),
            ])
            .split(right);

        let mut schema_lines = vec![Line::from(Span::styled(
            " Schema ",
            Style::default()
                .fg(theme.accent)
                .bg(theme.surface)
                .add_modifier(Modifier::BOLD),
        ))];
        for col in &self.schema {
            schema_lines.push(Line::from(Span::styled(
                format!(
                    " {} {}{}{}",
                    col.name,
                    col.decl_type,
                    if col.pk { " PK" } else { "" },
                    if col.notnull { " NOT NULL" } else { "" }
                ),
                Style::default().fg(theme.key).bg(theme.bg),
            )));
        }
        frame.render_widget(
            Paragraph::new(schema_lines).style(theme.base_style()),
            right_chunks[0],
        );

        let mut row_lines = Vec::new();
        let header = self.result.headers.join(" | ");
        row_lines.push(Line::from(Span::styled(
            format!(" {header}"),
            Style::default()
                .fg(theme.fg)
                .bg(theme.surface)
                .add_modifier(Modifier::BOLD),
        )));
        let vh = right_chunks[1].height.saturating_sub(1) as usize;
        if self.row_sel < self.scroll_y {
            self.scroll_y = self.row_sel;
        } else if self.row_sel >= self.scroll_y + vh.max(1) {
            self.scroll_y = self.row_sel + 1 - vh.max(1);
        }
        let end = (self.scroll_y + vh).min(self.result.rows.len());
        for i in self.scroll_y..end {
            let sel = i == self.row_sel;
            row_lines.push(Line::from(Span::styled(
                format!(" {}", self.result.rows[i].join(" | ")),
                Style::default()
                    .fg(if sel { theme.selection_fg } else { theme.fg })
                    .bg(if sel { theme.selection_bg } else { theme.bg }),
            )));
        }
        frame.render_widget(
            Paragraph::new(row_lines).style(theme.base_style()),
            right_chunks[1],
        );

        if self.sql_mode {
            let bar = Line::from(vec![
                Span::styled(
                    " SQL> ",
                    Style::default()
                        .fg(theme.warning)
                        .bg(theme.surface)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}█", self.sql_query),
                    Style::default().fg(theme.fg).bg(theme.surface),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(bar).style(theme.surface_style()),
                right_chunks[2],
            );
        }
    }

    pub fn status_left(&self) -> String {
        if let Some(err) = &self.error {
            return format!("SQLite: {err}");
        }
        let table = self
            .objects
            .get(self.selected_obj)
            .map(|o| o.name.as_str())
            .unwrap_or("-");
        format!(
            "SQLite • {table} • page {} • {} rows total • cap {SQLITE_PAGE_ROWS}",
            self.page + 1,
            self.total_rows
        )
    }

    pub fn status_right(&self) -> String {
        format!("row {}/{}", self.row_sel + 1, self.result.rows.len().max(1))
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Tab / h / l", "Switch tables / schema / rows"),
            ("Enter", "Open selected table"),
            ("n / p", "Next / previous page"),
            (":", "Read-only SQL prompt"),
            ("y", "Copy current row"),
            ("r", "Reload"),
        ]
    }
}
