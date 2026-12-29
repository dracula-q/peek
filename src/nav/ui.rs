//! Directory viewer, sidebar, fuzzy finder, project search and code outline.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::action::NavAction;
use super::fuzzy::rank;
use super::gitignore::IgnoreIndex;
use super::palette::NavPalette;
use super::preview::{Preview, load_preview};
use super::search::{SearchOptions, SearchResult, parse_exclusions, search_project};
use super::symbols::{OutlineBackend, Symbol, extract_outline_from_path, language_for_path};
use super::tree::FileTree;
use super::walk::{WalkOptions, index_files};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Tree,
    Preview,
    Fuzzy,
    Search,
    Outline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchField {
    Query,
    Exclude,
}

pub struct NavViewer {
    pub tree: FileTree,
    preview: Preview,
    preview_scroll: usize,
    show_preview: bool,
    focus: Focus,
    fuzzy_query: String,
    fuzzy_sel: usize,
    fuzzy_index: Vec<(String, PathBuf)>,
    search_query: String,
    search_exclude: String,
    search_field: SearchField,
    search_regex: bool,
    search_case: bool,
    search_result: SearchResult,
    search_sel: usize,
    search_dirty: bool,
    outline: Vec<Symbol>,
    outline_sel: usize,
    outline_error: Option<String>,
    outline_path: Option<PathBuf>,
    outline_backend: Option<OutlineBackend>,
    last_area: Rect,
    last_tree_area: Rect,
    last_preview_area: Rect,
    last_search_area: Rect,
    last_outline_area: Rect,
    status: String,
}

impl NavViewer {
    pub fn open_directory(root: impl Into<PathBuf>) -> Self {
        let tree = FileTree::open(root);
        let mut viewer = Self {
            tree,
            preview: Preview::empty(),
            preview_scroll: 0,
            show_preview: true,
            focus: Focus::Tree,
            fuzzy_query: String::new(),
            fuzzy_sel: 0,
            fuzzy_index: Vec::new(),
            search_query: String::new(),
            search_exclude: String::new(),
            search_field: SearchField::Query,
            search_regex: true,
            search_case: false,
            search_result: SearchResult::default(),
            search_sel: 0,
            search_dirty: true,
            outline: Vec::new(),
            outline_sel: 0,
            outline_error: None,
            outline_path: None,
            outline_backend: None,
            last_area: Rect::default(),
            last_tree_area: Rect::default(),
            last_preview_area: Rect::default(),
            last_search_area: Rect::default(),
            last_outline_area: Rect::default(),
            status: String::new(),
        };
        viewer.refresh_preview();
        if let Some(msg) = viewer.tree.git_message() {
            viewer.status = msg.to_string();
        }
        viewer
    }

    pub fn root(&self) -> &Path {
        &self.tree.root
    }

    pub fn is_capturing_input(&self) -> bool {
        matches!(self.focus, Focus::Fuzzy | Focus::Search)
    }

    pub fn current_line(&self) -> usize {
        match self.focus {
            Focus::Preview => self.preview_scroll + 1,
            Focus::Search => self
                .search_result
                .hits
                .get(self.search_sel)
                .map(|h| h.line)
                .unwrap_or(1),
            Focus::Outline => self
                .outline
                .get(self.outline_sel)
                .map(|s| s.line)
                .unwrap_or(1),
            _ => self.tree.selected + 1,
        }
    }

    pub fn status_left(&self) -> String {
        let root = self.tree.root.display();
        let n = self.tree.rows().len();
        let git = if self.tree.git_available() {
            "git"
        } else {
            "no-git"
        };
        format!("{root}  {n} entries  {git}")
    }

    pub fn status_right(&self) -> String {
        if !self.status.is_empty() {
            return self.status.clone();
        }
        if let Some(row) = self.tree.selected_row() {
            return row.rel.clone();
        }
        String::new()
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j/k", "Move selection"),
            ("h/l", "Collapse / expand"),
            ("Enter", "Open file or expand directory"),
            ("Space", "Toggle directory"),
            ("/", "Fuzzy find file"),
            ("f", "Project search (regex)"),
            ("o", "Code outline"),
            ("p", "Toggle preview"),
            ("g", "Refresh git status"),
            ("H", "Toggle hidden files"),
            ("i", "Toggle ignored files"),
            ("r", "Reload tree"),
            ("y", "Copy selected path"),
            ("Tab", "Cycle tree / preview / outline"),
            ("n/N", "Next / previous search hit"),
        ]
    }

    pub fn reload(&mut self) {
        self.tree.reload();
        self.fuzzy_index.clear();
        self.refresh_preview();
        self.status = "tree reloaded".into();
    }

    pub fn tick(&mut self) {}

    pub fn shutdown(&mut self) {
        self.fuzzy_index.clear();
        self.outline.clear();
        self.outline_backend = None;
        self.search_result.hits.clear();
        self.preview = Preview::empty();
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        if self.focus == Focus::Preview {
            self.preview_scroll = line_1based.saturating_sub(1);
        } else if !self.search_result.hits.is_empty() {
            if let Some(idx) = self
                .search_result
                .hits
                .iter()
                .position(|h| h.line == line_1based)
            {
                self.search_sel = idx;
            }
        }
    }

    pub fn reveal_path(&mut self, path: &Path) {
        self.tree.reveal(path);
        self.refresh_preview();
    }

    fn refresh_preview(&mut self) {
        self.preview_scroll = 0;
        let Some(row) = self.tree.selected_row().cloned() else {
            self.preview = Preview::empty();
            return;
        };
        if row.is_dir {
            self.preview = Preview::empty();
            self.preview.path = row.path.clone();
            self.preview.format_label = "DIR".into();
            self.preview.error = Some(format!("directory {}", row.rel));
            self.load_outline_for(&row.path);
            return;
        }
        if self.show_preview {
            self.preview = load_preview(&row.path);
        }
        self.load_outline_for(&row.path);
    }

    fn load_outline_for(&mut self, path: &Path) {
        if language_for_path(path).is_none() {
            self.outline.clear();
            self.outline_error = None;
            self.outline_backend = None;
            self.outline_path = Some(path.to_path_buf());
            return;
        }
        match extract_outline_from_path(path) {
            Ok(outline) => {
                self.outline = outline.symbols;
                self.outline_backend = Some(outline.backend);
                self.outline_error = None;
                self.outline_sel = 0;
                self.outline_path = Some(path.to_path_buf());
            }
            Err(err) => {
                self.outline.clear();
                self.outline_backend = None;
                self.outline_error = Some(err);
                self.outline_path = Some(path.to_path_buf());
            }
        }
    }

    fn ensure_fuzzy_index(&mut self) {
        if !self.fuzzy_index.is_empty() {
            return;
        }
        let mut ignore = IgnoreIndex::new(&self.tree.root);
        let opts = WalkOptions {
            show_hidden: self.tree.show_hidden(),
            show_ignored: false,
            ..WalkOptions::default()
        };
        let index = index_files(&self.tree.root, &mut ignore, &opts);
        self.fuzzy_index = index.files.into_iter().map(|e| (e.rel, e.path)).collect();
    }

    fn fuzzy_hits(&self) -> Vec<usize> {
        rank(&self.fuzzy_query, &self.fuzzy_index, |item| item.0.as_str())
            .into_iter()
            .map(|h| h.index)
            .collect()
    }

    fn run_search(&mut self) {
        let opts = SearchOptions {
            regex: self.search_regex,
            case_sensitive: self.search_case,
            exclusions: parse_exclusions(&self.search_exclude),
            ..SearchOptions::default()
        };
        self.search_result = search_project(&self.tree.root, &self.search_query, &opts);
        self.search_sel = 0;
        self.search_dirty = false;
        if let Some(err) = &self.search_result.error {
            self.status = err.clone();
        } else {
            self.status = format!(
                "{} hits in {} files{}",
                self.search_result.hits.len(),
                self.search_result.files_scanned,
                if self.search_result.truncated {
                    " (truncated)"
                } else {
                    ""
                }
            );
        }
    }

    fn open_selected(&mut self, preview: bool) -> NavAction {
        let Some(row) = self.tree.selected_row().cloned() else {
            return NavAction::None;
        };
        if row.is_dir {
            self.tree.toggle_selected();
            self.refresh_preview();
            return NavAction::None;
        }
        if preview {
            NavAction::preview_file(row.path)
        } else {
            NavAction::open_file(row.path)
        }
    }

    fn jump_search_hit(&self) -> NavAction {
        let Some(hit) = self.search_result.hits.get(self.search_sel) else {
            return NavAction::None;
        };
        NavAction::open_at(hit.path.clone(), hit.line, Some(hit.column))
    }

    fn jump_outline(&self) -> NavAction {
        let Some(sym) = self.outline.get(self.outline_sel) else {
            return NavAction::None;
        };
        let Some(path) = self.outline_path.clone() else {
            return NavAction::None;
        };
        NavAction::Jump {
            path,
            line: sym.line,
            column: Some(sym.column),
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> NavAction {
        match self.focus {
            Focus::Fuzzy => self.handle_fuzzy_key(key),
            Focus::Search => self.handle_search_key(key),
            Focus::Outline => self.handle_outline_key(key),
            Focus::Preview => self.handle_preview_key(key),
            Focus::Tree => self.handle_tree_key(key),
        }
    }

    fn handle_tree_key(&mut self, key: KeyEvent) -> NavAction {
        match (key.code, key.modifiers) {
            (KeyCode::Char('j'), KeyModifiers::NONE) | (KeyCode::Down, _) => {
                self.tree.move_sel(1);
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Char('k'), KeyModifiers::NONE) | (KeyCode::Up, _) => {
                self.tree.move_sel(-1);
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Char('g'), KeyModifiers::NONE) => {
                // `g` refreshes git; `gg` is not used. Home still goes to top.
                self.tree.reload();
                self.refresh_preview();
                self.status = self
                    .tree
                    .git_message()
                    .unwrap_or("git status refreshed")
                    .to_string();
                NavAction::Status(self.status.clone())
            }
            (KeyCode::Home, _) => {
                self.tree.select_first();
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Char('G'), _) | (KeyCode::End, _) => {
                self.tree.select_last();
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) | (KeyCode::PageDown, _) => {
                self.tree.move_sel(10);
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) | (KeyCode::PageUp, _) => {
                self.tree.move_sel(-10);
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Char('l'), KeyModifiers::NONE) | (KeyCode::Right, _) => {
                self.tree.expand_selected();
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Char(' '), KeyModifiers::NONE) => {
                self.tree.toggle_selected();
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Char('h'), KeyModifiers::NONE) | (KeyCode::Left, _) => {
                self.tree.collapse_selected();
                self.refresh_preview();
                NavAction::None
            }
            (KeyCode::Enter, _) => self.open_selected(false),
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                self.ensure_fuzzy_index();
                self.fuzzy_query.clear();
                self.fuzzy_sel = 0;
                self.focus = Focus::Fuzzy;
                NavAction::None
            }
            (KeyCode::Char('f'), KeyModifiers::NONE) => {
                self.focus = Focus::Search;
                self.search_field = SearchField::Query;
                NavAction::None
            }
            (KeyCode::Char('o'), KeyModifiers::NONE) => {
                self.focus = Focus::Outline;
                NavAction::None
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                self.show_preview = !self.show_preview;
                self.refresh_preview();
                NavAction::Status(if self.show_preview {
                    "preview on".into()
                } else {
                    "preview off".into()
                })
            }
            (KeyCode::Char('H'), _) => {
                self.tree.toggle_hidden();
                self.fuzzy_index.clear();
                self.refresh_preview();
                NavAction::Status(if self.tree.show_hidden() {
                    "hidden files: shown".into()
                } else {
                    "hidden files: hidden".into()
                })
            }
            (KeyCode::Char('i'), KeyModifiers::NONE) => {
                self.tree.toggle_ignored();
                self.refresh_preview();
                NavAction::Status(if self.tree.show_ignored() {
                    "ignored files: shown".into()
                } else {
                    "ignored files: hidden".into()
                })
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                self.reload();
                NavAction::Status("tree reloaded".into())
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(row) = self.tree.selected_row() {
                    NavAction::Copy {
                        label: "path".into(),
                        text: row.path.display().to_string(),
                    }
                } else {
                    NavAction::None
                }
            }
            (KeyCode::Tab, _) => {
                self.focus = if self.show_preview {
                    Focus::Preview
                } else {
                    Focus::Outline
                };
                NavAction::None
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => self.step_search(1),
            (KeyCode::Char('N'), _) => self.step_search(-1),
            _ => NavAction::None,
        }
    }

    fn step_search(&mut self, delta: isize) -> NavAction {
        if self.search_result.hits.is_empty() {
            return NavAction::Status("no search hits".into());
        }
        let len = self.search_result.hits.len() as isize;
        self.search_sel = (self.search_sel as isize + delta).rem_euclid(len) as usize;
        self.jump_search_hit()
    }

    fn handle_preview_key(&mut self, key: KeyEvent) -> NavAction {
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) | (KeyCode::Tab, _) | (KeyCode::Char('h'), KeyModifiers::NONE) => {
                self.focus = Focus::Tree;
                NavAction::None
            }
            (KeyCode::Char('j'), KeyModifiers::NONE) | (KeyCode::Down, _) => {
                self.preview_scroll = self.preview_scroll.saturating_add(1);
                NavAction::None
            }
            (KeyCode::Char('k'), KeyModifiers::NONE) | (KeyCode::Up, _) => {
                self.preview_scroll = self.preview_scroll.saturating_sub(1);
                NavAction::None
            }
            (KeyCode::Enter, _) => self.open_selected(false),
            (KeyCode::Char('o'), KeyModifiers::NONE) => {
                self.focus = Focus::Outline;
                NavAction::None
            }
            _ => self.handle_tree_key(key),
        }
    }

    fn handle_outline_key(&mut self, key: KeyEvent) -> NavAction {
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) | (KeyCode::Tab, _) => {
                self.focus = Focus::Tree;
                NavAction::None
            }
            (KeyCode::Char('j'), KeyModifiers::NONE) | (KeyCode::Down, _) => {
                if !self.outline.is_empty() {
                    self.outline_sel = (self.outline_sel + 1).min(self.outline.len() - 1);
                }
                NavAction::None
            }
            (KeyCode::Char('k'), KeyModifiers::NONE) | (KeyCode::Up, _) => {
                self.outline_sel = self.outline_sel.saturating_sub(1);
                NavAction::None
            }
            (KeyCode::Enter, _) => self.jump_outline(),
            _ => NavAction::None,
        }
    }

    fn handle_fuzzy_key(&mut self, key: KeyEvent) -> NavAction {
        match key.code {
            KeyCode::Esc => {
                self.focus = Focus::Tree;
                NavAction::None
            }
            KeyCode::Enter => {
                let hits = self.fuzzy_hits();
                if let Some(&idx) = hits.get(self.fuzzy_sel)
                    && let Some((_, path)) = self.fuzzy_index.get(idx)
                {
                    let path = path.clone();
                    self.tree.reveal(&path);
                    self.refresh_preview();
                    self.focus = Focus::Tree;
                    return NavAction::open_file(path);
                }
                NavAction::None
            }
            KeyCode::Down => {
                let n = self.fuzzy_hits().len();
                if n > 0 {
                    self.fuzzy_sel = (self.fuzzy_sel + 1).min(n - 1);
                }
                NavAction::None
            }
            KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let n = self.fuzzy_hits().len();
                if n > 0 {
                    self.fuzzy_sel = (self.fuzzy_sel + 1).min(n - 1);
                }
                NavAction::None
            }
            KeyCode::Up => {
                self.fuzzy_sel = self.fuzzy_sel.saturating_sub(1);
                NavAction::None
            }
            KeyCode::Backspace => {
                self.fuzzy_query.pop();
                self.fuzzy_sel = 0;
                NavAction::None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.fuzzy_query.push(c);
                self.fuzzy_sel = 0;
                NavAction::None
            }
            _ => NavAction::None,
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> NavAction {
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) => {
                self.focus = Focus::Tree;
                NavAction::None
            }
            (KeyCode::Tab, _) => {
                self.search_field = match self.search_field {
                    SearchField::Query => SearchField::Exclude,
                    SearchField::Exclude => SearchField::Query,
                };
                NavAction::None
            }
            (KeyCode::Enter, _) => {
                if self.search_dirty || self.search_result.hits.is_empty() {
                    self.run_search();
                    return NavAction::Status(self.status.clone());
                }
                self.jump_search_hit()
            }
            (KeyCode::Down, _) => {
                if !self.search_result.hits.is_empty() {
                    self.search_sel = (self.search_sel + 1).min(self.search_result.hits.len() - 1);
                }
                NavAction::None
            }
            (KeyCode::Up, _) => {
                self.search_sel = self.search_sel.saturating_sub(1);
                NavAction::None
            }
            (KeyCode::Char('r'), KeyModifiers::CONTROL) => {
                self.search_regex = !self.search_regex;
                self.search_dirty = true;
                NavAction::Status(if self.search_regex {
                    "search: regex".into()
                } else {
                    "search: literal".into()
                })
            }
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
                self.search_case = !self.search_case;
                self.search_dirty = true;
                NavAction::Status(if self.search_case {
                    "search: case sensitive".into()
                } else {
                    "search: case insensitive".into()
                })
            }
            (KeyCode::Backspace, _) => {
                match self.search_field {
                    SearchField::Query => {
                        self.search_query.pop();
                    }
                    SearchField::Exclude => {
                        self.search_exclude.pop();
                    }
                }
                self.search_dirty = true;
                NavAction::None
            }
            (KeyCode::Char(c), mods) if !mods.contains(KeyModifiers::CONTROL) => {
                match self.search_field {
                    SearchField::Query => self.search_query.push(c),
                    SearchField::Exclude => self.search_exclude.push(c),
                }
                self.search_dirty = true;
                NavAction::None
            }
            _ => NavAction::None,
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> NavAction {
        self.last_area = area;
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                if self.focus == Focus::Preview {
                    self.preview_scroll = self.preview_scroll.saturating_add(3);
                } else {
                    self.tree.move_sel(3);
                    self.refresh_preview();
                }
                NavAction::None
            }
            MouseEventKind::ScrollUp => {
                if self.focus == Focus::Preview {
                    self.preview_scroll = self.preview_scroll.saturating_sub(3);
                } else {
                    self.tree.move_sel(-3);
                    self.refresh_preview();
                }
                NavAction::None
            }
            MouseEventKind::Down(MouseButton::Left) => self.click(mouse.column, mouse.row),
            _ => NavAction::None,
        }
    }

    fn click(&mut self, x: u16, y: u16) -> NavAction {
        if contains(self.last_tree_area, x, y) {
            let row = y.saturating_sub(self.last_tree_area.y) as usize + self.tree.scroll;
            if row < self.tree.rows().len() {
                self.tree.selected = row;
                self.focus = Focus::Tree;
                self.refresh_preview();
                if let Some(r) = self.tree.selected_row()
                    && r.is_dir
                {
                    self.tree.toggle_selected();
                    self.refresh_preview();
                }
            }
            return NavAction::None;
        }
        if contains(self.last_preview_area, x, y) {
            self.focus = Focus::Preview;
            return self.open_selected(true);
        }
        if contains(self.last_search_area, x, y) {
            let row = y.saturating_sub(self.last_search_area.y.saturating_add(2)) as usize;
            if row < self.search_result.hits.len() {
                self.search_sel = row;
                self.focus = Focus::Search;
                return self.jump_search_hit();
            }
        }
        if contains(self.last_outline_area, x, y) {
            let row = y.saturating_sub(self.last_outline_area.y.saturating_add(1)) as usize;
            if row < self.outline.len() {
                self.outline_sel = row;
                self.focus = Focus::Outline;
                return self.jump_outline();
            }
        }
        NavAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, pal: &NavPalette) {
        self.last_area = area;
        if area.width < 8 || area.height < 3 {
            return;
        }
        let search_h = if self.focus == Focus::Search || !self.search_result.hits.is_empty() {
            8.min(area.height.saturating_sub(3))
        } else {
            0
        };
        let outline_w = if self.focus == Focus::Outline {
            28.min(area.width / 3)
        } else {
            0
        };
        let vert = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(search_h)])
            .split(area);
        let body = vert[0];
        self.last_search_area = vert[1];

        let tree_pct = if self.show_preview { 38 } else { 100 };
        let horiz = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(tree_pct),
                Constraint::Min(0),
                Constraint::Length(outline_w),
            ])
            .split(body);
        self.last_tree_area = horiz[0];
        self.last_preview_area = horiz[1];
        self.last_outline_area = horiz[2];

        self.render_tree(frame, horiz[0], pal);
        if self.show_preview && horiz[1].width > 0 {
            self.render_preview(frame, horiz[1], pal);
        }
        if outline_w > 0 {
            self.render_outline(frame, horiz[2], pal);
        }
        if search_h > 0 {
            self.render_search(frame, vert[1], pal);
        }
        if self.focus == Focus::Fuzzy {
            self.render_fuzzy(frame, area, pal);
        }
    }

    fn render_tree(&mut self, frame: &mut Frame, area: Rect, pal: &NavPalette) {
        let focused = self.focus == Focus::Tree;
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" files ")
            .border_style(border_style(pal, focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let height = inner.height as usize;
        if self.tree.selected < self.tree.scroll {
            self.tree.scroll = self.tree.selected;
        }
        if height > 0 && self.tree.selected >= self.tree.scroll + height {
            self.tree.scroll = self.tree.selected + 1 - height;
        }
        let mut lines = Vec::new();
        for (i, row) in self
            .tree
            .rows()
            .iter()
            .enumerate()
            .skip(self.tree.scroll)
            .take(height)
        {
            let indent = "  ".repeat(row.depth);
            let mark = if row.is_dir {
                if row.expanded { "▾ " } else { "▸ " }
            } else {
                "  "
            };
            let git = row.git.map(|g| g.badge()).unwrap_or(" ");
            let mut text = format!("{indent}{mark}{} {git}", row.name);
            text = truncate(&text, inner.width as usize);
            let mut style = Style::default().fg(pal.fg);
            if row.ignored {
                style = Style::default().fg(pal.muted);
            }
            if let Some(g) = row.git {
                style = style.fg(match g {
                    super::gitstatus::GitMark::Untracked => pal.info,
                    super::gitstatus::GitMark::Deleted => pal.error,
                    super::gitstatus::GitMark::Conflict => pal.error,
                    super::gitstatus::GitMark::Added => pal.success,
                    _ => pal.warning,
                });
            }
            if i == self.tree.selected {
                style = Style::default()
                    .fg(pal.selection_fg)
                    .bg(pal.selection_bg)
                    .add_modifier(Modifier::BOLD);
            }
            lines.push(Line::from(Span::styled(text, style)));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn render_preview(&self, frame: &mut Frame, area: Rect, pal: &NavPalette) {
        let focused = self.focus == Focus::Preview;
        let title = if self.preview.path.as_os_str().is_empty() {
            " preview ".to_string()
        } else {
            format!(
                " preview {} [{}] ",
                self.preview
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(""),
                self.preview.format_label
            )
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(border_style(pal, focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if let Some(err) = &self.preview.error {
            frame.render_widget(
                Paragraph::new(err.as_str()).style(Style::default().fg(pal.muted)),
                inner,
            );
            return;
        }
        if self.preview.binary {
            frame.render_widget(
                Paragraph::new(self.preview.status_line()).style(Style::default().fg(pal.warning)),
                inner,
            );
            return;
        }
        let height = inner.height as usize;
        let mut lines = Vec::new();
        for (i, line) in self
            .preview
            .lines
            .iter()
            .enumerate()
            .skip(self.preview_scroll)
            .take(height)
        {
            let num = format!("{:>4} ", i + 1);
            let body = truncate(line, inner.width.saturating_sub(5) as usize);
            lines.push(Line::from(vec![
                Span::styled(num, Style::default().fg(pal.muted)),
                Span::styled(body, Style::default().fg(pal.fg)),
            ]));
        }
        if self.preview.truncated {
            lines.push(Line::from(Span::styled(
                "… truncated",
                Style::default().fg(pal.warning),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn render_outline(&self, frame: &mut Frame, area: Rect, pal: &NavPalette) {
        let focused = self.focus == Focus::Outline;
        let title = match self.outline_backend {
            Some(backend) => format!(" outline · {} ", backend.label()),
            None => " outline ".into(),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(border_style(pal, focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if let Some(err) = &self.outline_error {
            frame.render_widget(
                Paragraph::new(err.as_str()).style(Style::default().fg(pal.warning)),
                inner,
            );
            return;
        }
        if self.outline.is_empty() {
            frame.render_widget(
                Paragraph::new("no symbols").style(Style::default().fg(pal.muted)),
                inner,
            );
            return;
        }
        let mut lines = Vec::new();
        for (i, sym) in self.outline.iter().enumerate().take(inner.height as usize) {
            let indent = "  ".repeat(sym.depth.min(6));
            let text = truncate(
                &format!("{indent}{} {}", short_kind(sym.kind), sym.name),
                inner.width as usize,
            );
            let style = if i == self.outline_sel && focused {
                Style::default().fg(pal.selection_fg).bg(pal.selection_bg)
            } else {
                Style::default().fg(pal.fg)
            };
            lines.push(Line::from(Span::styled(text, style)));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn render_search(&self, frame: &mut Frame, area: Rect, pal: &NavPalette) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" project search  Enter=run/jump  Tab=field  Ctrl-r=regex  Ctrl-c=case ")
            .border_style(border_style(pal, self.focus == Focus::Search));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mut lines = Vec::new();
        let q_style = if self.search_field == SearchField::Query && self.focus == Focus::Search {
            Style::default().fg(pal.search_fg).bg(pal.search_bg)
        } else {
            Style::default().fg(pal.fg)
        };
        let e_style = if self.search_field == SearchField::Exclude && self.focus == Focus::Search {
            Style::default().fg(pal.search_fg).bg(pal.search_bg)
        } else {
            Style::default().fg(pal.fg)
        };
        lines.push(Line::from(vec![
            Span::styled(" /", Style::default().fg(pal.accent)),
            Span::styled(format!("{} ", self.search_query), q_style),
            Span::styled(
                format!(
                    " [{}{}]",
                    if self.search_regex { "re" } else { "lit" },
                    if self.search_case { " Aa" } else { "" }
                ),
                Style::default().fg(pal.muted),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled(" exclude ", Style::default().fg(pal.muted)),
            Span::styled(self.search_exclude.clone(), e_style),
        ]));
        if let Some(err) = &self.search_result.error {
            lines.push(Line::from(Span::styled(
                err.clone(),
                Style::default().fg(pal.error),
            )));
        }
        let room = inner.height.saturating_sub(2) as usize;
        for (i, hit) in self.search_result.hits.iter().enumerate().take(room) {
            let text = truncate(
                &format!("{}:{}  {}", hit.rel, hit.line, hit.snippet),
                inner.width as usize,
            );
            let style = if i == self.search_sel {
                Style::default().fg(pal.selection_fg).bg(pal.selection_bg)
            } else {
                Style::default().fg(pal.fg)
            };
            lines.push(Line::from(Span::styled(text, style)));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn render_fuzzy(&self, frame: &mut Frame, area: Rect, pal: &NavPalette) {
        let w = area.width.saturating_sub(8).min(72);
        let h = area.height.saturating_sub(4).min(18);
        let popup = Rect {
            x: area.x + (area.width.saturating_sub(w)) / 2,
            y: area.y + 1,
            width: w,
            height: h,
        };
        frame.render_widget(Clear, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" fuzzy ")
            .border_style(Style::default().fg(pal.accent));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        let hits = self.fuzzy_hits();
        let mut lines = vec![Line::from(vec![
            Span::styled("> ", Style::default().fg(pal.accent)),
            Span::styled(
                self.fuzzy_query.clone(),
                Style::default().fg(pal.search_fg).bg(pal.search_bg),
            ),
        ])];
        for (vis, &idx) in hits
            .iter()
            .enumerate()
            .take(inner.height.saturating_sub(1) as usize)
        {
            let Some((rel, _)) = self.fuzzy_index.get(idx) else {
                continue;
            };
            let style = if vis == self.fuzzy_sel {
                Style::default().fg(pal.selection_fg).bg(pal.selection_bg)
            } else {
                Style::default().fg(pal.fg)
            };
            lines.push(Line::from(Span::styled(
                truncate(rel, inner.width as usize),
                style,
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// Sidebar used next to an open document: tree + outline of the current file.
pub struct NavSidebar {
    pub viewer: NavViewer,
}

impl NavSidebar {
    pub fn for_document(current: &Path) -> Self {
        let root = super::pathutil::find_project_root(current);
        let mut viewer = NavViewer::open_directory(root);
        viewer.show_preview = false;
        viewer.reveal_path(current);
        Self { viewer }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> NavAction {
        self.viewer.handle_key(key)
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> NavAction {
        self.viewer.handle_mouse(mouse, area)
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, pal: &NavPalette) {
        self.viewer.render(frame, area, pal);
    }

    pub fn is_capturing_input(&self) -> bool {
        self.viewer.is_capturing_input()
    }
}

fn contains(area: Rect, x: u16, y: u16) -> bool {
    x >= area.x
        && x < area.x.saturating_add(area.width)
        && y >= area.y
        && y < area.y.saturating_add(area.height)
}

fn border_style(pal: &NavPalette, focused: bool) -> Style {
    if focused {
        Style::default().fg(pal.accent)
    } else {
        Style::default().fg(pal.border)
    }
}

fn truncate(s: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if s.width() <= max_w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw + 1 > max_w {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}

fn short_kind(kind: &str) -> &'static str {
    match kind {
        "function_item"
        | "function_definition"
        | "function_declaration"
        | "function_signature"
        | "generator_function_declaration" => "fn",
        "method_definition"
        | "method_declaration"
        | "method_signature"
        | "abstract_method_signature" => "meth",
        "struct_item" => "struct",
        "enum_item" | "enum_declaration" => "enum",
        "union_item" => "union",
        "trait_item" | "interface_declaration" => "trait",
        "impl_item" => "impl",
        "mod_item" => "mod",
        "class_definition" | "class_declaration" | "class" => "class",
        "type_item" | "type_spec" | "type_alias_declaration" => "type",
        "const_item" => "const",
        "static_item" => "static",
        "macro_definition" => "macro",
        "lexical_declaration" | "variable_declaration" => "let",
        _ => "sym",
    }
}
