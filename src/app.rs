use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui_image::picker::Picker;
use unicode_width::UnicodeWidthStr;

use crate::clipboard::copy_to_clipboard;
use crate::commands::{self, CommandSpec, filter_commands};
use crate::config::{Config, Keymap};
use crate::diff::host_gutter_marks;
use crate::host::{self, GutterMark};
use crate::limits::Limits;
use crate::nav::NavSidebar;
use crate::open::{DocSource, OpenRequest};
use crate::session::Session;
use crate::theme::{Theme, ThemeName};
use crate::viewers::editor::EditorOutcome;
use crate::viewers::markdown::MarkdownPreview;
use crate::viewers::{DocumentTab, ViewerAction};
use crate::watcher::FileWatcher;

const TOAST_TTL: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalEditRequest {
    pub tab_idx: usize,
    pub path: PathBuf,
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Overlay {
    None,
    Palette,
    Goto,
    Open,
    Recent,
}

#[derive(Debug, Clone)]
struct HistoryEntry {
    tab_idx: usize,
    path: Option<PathBuf>,
    line: usize,
    anchor: Option<String>,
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
    tab_hitboxes: Vec<(u16, u16, usize)>,
    last_tab_bar_y: u16,
    last_content_area: Rect,
    picker: Picker,
    full_width: bool,
    wrap: bool,
    keymap: Keymap,
    limits: Limits,
    persist_session: bool,
    session: Session,
    overlay: Overlay,
    overlay_query: String,
    overlay_selected: usize,
    closed_tabs: Vec<DocumentTab>,
    split: bool,
    split_tab: usize,
    split_focus_right: bool,
    last_right_area: Rect,
    sidebar: bool,
    sidebar_focus: bool,
    nav_sidebar: Option<NavSidebar>,
    last_sidebar_area: Rect,
    preview: Option<DocumentTab>,
    md_preview: Option<MarkdownPreview>,
    md_live_preview: bool,
    gutter_done: Vec<PathBuf>,
    history: Vec<HistoryEntry>,
    history_idx: usize,
    extra_commands: Vec<CommandSpec>,
}

impl App {
    pub fn new(tabs: Vec<DocumentTab>, theme_name: ThemeName, watch_enabled: bool) -> Self {
        let paths: Vec<PathBuf> = tabs.iter().filter_map(|t| t.path.clone()).collect();
        let watcher = FileWatcher::new(&paths, watch_enabled);
        let mut app = Self {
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
            picker: Picker::halfblocks(),
            full_width: false,
            wrap: false,
            keymap: Keymap::default(),
            limits: Limits::default(),
            persist_session: false,
            session: Session::default(),
            overlay: Overlay::None,
            overlay_query: String::new(),
            overlay_selected: 0,
            closed_tabs: Vec::new(),
            split: false,
            split_tab: 0,
            split_focus_right: false,
            last_right_area: Rect::default(),
            sidebar: false,
            sidebar_focus: false,
            nav_sidebar: None,
            last_sidebar_area: Rect::default(),
            preview: None,
            md_preview: None,
            md_live_preview: false,
            gutter_done: Vec::new(),
            history: Vec::new(),
            history_idx: 0,
            extra_commands: Vec::new(),
        };
        app.record_history();
        app
    }

    pub fn configure(
        &mut self,
        config: &Config,
        picker: Picker,
        full_width: bool,
        persist_session: bool,
    ) {
        self.picker = picker;
        self.full_width = full_width;
        self.wrap = config.wrap;
        self.keymap = config.keymap.clone();
        self.limits = config.limits;
        self.persist_session = persist_session;
        if persist_session {
            self.session = crate::session::load();
        }
        self.apply_wrap();
        if persist_session {
            self.restore_positions();
        }
        if let Some(warn) = &config.warning {
            self.flash_toast(warn.clone());
        }
    }

    pub fn set_extra_commands(&mut self, cmds: Vec<CommandSpec>) {
        self.extra_commands = cmds;
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn persist_if_needed(&mut self) {
        self.remember_active_position();
        if self.persist_session
            && let Err(err) = crate::session::save(&self.session)
        {
            self.flash_toast(format!("session save failed: {err}"));
        }
    }

    pub fn shutdown_viewers(&mut self) {
        for tab in &mut self.tabs {
            tab.viewer.shutdown();
        }
        if let Some(preview) = self.preview.as_mut() {
            preview.viewer.shutdown();
        }
        if let Some(sidebar) = self.nav_sidebar.as_mut() {
            sidebar.viewer.shutdown();
        }
    }

    pub fn active_tab(&self) -> Option<&DocumentTab> {
        self.tabs.get(self.focused_tab_index())
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut DocumentTab> {
        let idx = self.focused_tab_index();
        self.tabs.get_mut(idx)
    }

    fn focused_tab_index(&self) -> usize {
        if self.split && self.split_focus_right && self.split_tab < self.tabs.len() {
            self.split_tab
        } else {
            self.active_tab
        }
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
        for tab in &mut self.tabs {
            tab.viewer.tick();
        }
        if let Some(preview) = self.preview.as_mut() {
            preview.viewer.tick();
        }
        self.apply_gutter_marks_lazy();
        if self.md_live_preview
            && let Some(tab) = self.tabs.get(self.active_tab)
            && let Some(editor) = tab.editor.as_ref()
        {
            let text = editor.text();
            let base = tab.path.as_deref().and_then(|p| p.parent());
            if let Some(preview) = self.md_preview.as_mut() {
                preview.set_content(&text, base);
            }
        }
        let changed = self.watcher.poll_reloads();
        if !changed.is_empty() {
            self.reload_paths(&changed);
        }
    }

    fn apply_gutter_marks_lazy(&mut self) {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            return;
        };
        if self.gutter_done.iter().any(|p| p == &path) {
            return;
        }
        if !matches!(tab.viewer, crate::viewers::Viewer::Text(_)) {
            self.gutter_done.push(path);
            return;
        }
        self.gutter_done.push(path.clone());
        if let Ok(marks) = host_gutter_marks(&path)
            && let Some(tab) = self.tabs.get_mut(self.active_tab)
        {
            tab.viewer.set_marks(marks);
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
        if self.keymap.quit.matches(key)
            || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            self.persist_if_needed();
            self.shutdown_viewers();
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

        if self.overlay != Overlay::None {
            self.handle_overlay_key(key);
            return;
        }

        if key.code == KeyCode::Char('?')
            && !self
                .active_tab()
                .is_some_and(|t| t.viewer.is_capturing_input() || t.is_editing())
            && !self
                .nav_sidebar
                .as_ref()
                .is_some_and(|s| s.is_capturing_input())
        {
            self.show_help = true;
            return;
        }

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
                            if exit_after && let Some(tab) = self.active_tab_mut() {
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
                    self.md_live_preview = false;
                    self.md_preview = None;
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
            .is_some_and(|t| t.viewer.is_capturing_input())
            || self
                .nav_sidebar
                .as_ref()
                .is_some_and(|s| s.is_capturing_input());

        if key.code == KeyCode::Esc && self.preview.is_some() {
            self.preview = None;
            return;
        }

        if self.sidebar && self.sidebar_focus && !capturing {
            if key.code == KeyCode::Esc {
                self.sidebar_focus = false;
                return;
            }
            if self.handle_core_key(key) {
                return;
            }
            let theme = self.theme.clone();
            let action = if let Some(sidebar) = self.nav_sidebar.as_mut() {
                sidebar.handle_key_host(key, &theme)
            } else {
                ViewerAction::None
            };
            self.apply_action(action);
            return;
        }

        if !capturing {
            if self.handle_core_key(key) {
                return;
            }

            if key.code == KeyCode::Char('e') && key.modifiers.contains(KeyModifiers::CONTROL) {
                let res = self
                    .active_tab_mut()
                    .map(DocumentTab::enter_edit_mode)
                    .unwrap_or_else(|| Err("No active tab".to_string()));
                match res {
                    Ok(()) => {
                        let wrap = self.wrap;
                        if let Some(tab) = self.active_tab_mut()
                            && let Some(ed) = tab.editor.as_mut()
                        {
                            ed.set_wrap(wrap);
                        }
                        self.maybe_start_md_preview();
                        self.flash_toast("Inline edit mode ([Ctrl-s] save, [Esc] view)");
                    }
                    Err(msg) => self.flash_toast(msg),
                }
                return;
            }

            if key.modifiers.contains(KeyModifiers::ALT)
                && let KeyCode::Char(c @ '1'..='9') = key.code
            {
                let idx = (c as u8 - b'1') as usize;
                if idx < self.tabs.len() {
                    self.switch_tab(idx);
                }
                return;
            }

            match (key.code, key.modifiers) {
                (KeyCode::Char('q'), KeyModifiers::NONE) => {
                    self.persist_if_needed();
                    self.shutdown_viewers();
                    self.should_quit = true;
                    return;
                }
                (KeyCode::Char('e'), KeyModifiers::NONE) => {
                    self.request_external_edit();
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
                        let next = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                        self.switch_tab(next);
                    }
                    return;
                }
                (KeyCode::Char(']'), KeyModifiers::NONE) => {
                    if self.tabs.len() > 1 {
                        let next = (self.active_tab + 1) % self.tabs.len();
                        self.switch_tab(next);
                    }
                    return;
                }
                (KeyCode::Char(c @ '1'..='9'), KeyModifiers::NONE) => {
                    let is_tree = self.active_tab().is_some_and(|t| t.viewer.is_tree());
                    if !is_tree && self.tabs.len() > 1 {
                        let idx = (c as u8 - b'1') as usize;
                        if idx < self.tabs.len() {
                            self.switch_tab(idx);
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
        if let Some(tab) = self.active_tab_mut() {
            tab.sync_markdown_source();
        }
        self.apply_action(action);
    }

    fn maybe_start_md_preview(&mut self) {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if tab.format != crate::format::Format::Markdown {
            return;
        }
        let content = tab
            .editor
            .as_ref()
            .map(|e| e.text())
            .or_else(|| tab.raw_content.clone())
            .unwrap_or_default();
        let base = tab.path.as_deref().and_then(|p| p.parent());
        let mut preview = MarkdownPreview::new(&content, base, self.picker.clone());
        if let Some(path) = tab.path.clone() {
            preview.set_source_path(path);
        }
        self.md_preview = Some(preview);
        self.md_live_preview = true;
    }

    fn handle_core_key(&mut self, key: KeyEvent) -> bool {
        if self.keymap.palette.matches(key) {
            self.open_overlay(Overlay::Palette);
            return true;
        }
        if self.keymap.goto_line.matches(key) {
            self.open_overlay(Overlay::Goto);
            return true;
        }
        if self.keymap.close_tab.matches(key) {
            self.close_active_tab();
            return true;
        }
        if self.keymap.open_file.matches(key) {
            self.open_overlay(Overlay::Open);
            return true;
        }
        if self.keymap.recent.matches(key) {
            self.open_overlay(Overlay::Recent);
            return true;
        }
        if self.keymap.restore_tab.matches(key) {
            self.restore_closed_tab();
            return true;
        }
        if self.keymap.wrap.matches(key) {
            self.toggle_wrap();
            return true;
        }
        if self.keymap.split.matches(key) {
            self.toggle_split();
            return true;
        }
        if self.keymap.split_focus.matches(key) {
            if self.split {
                self.split_focus_right = !self.split_focus_right;
            }
            return true;
        }
        if self.keymap.bookmark_toggle.matches(key) {
            self.toggle_bookmark();
            return true;
        }
        if self.keymap.bookmark_next.matches(key) {
            self.jump_bookmark(true);
            return true;
        }
        if self.keymap.bookmark_prev.matches(key) {
            self.jump_bookmark(false);
            return true;
        }
        if self.keymap.history_back.matches(key) {
            if self
                .active_tab()
                .is_some_and(|t| t.viewer.markdown_has_history_back())
            {
                return false;
            }
            self.history_back();
            return true;
        }
        if self.keymap.history_forward.matches(key) {
            if self
                .active_tab()
                .is_some_and(|t| t.viewer.markdown_has_history_forward())
            {
                return false;
            }
            self.history_forward();
            return true;
        }
        false
    }

    fn open_overlay(&mut self, overlay: Overlay) {
        self.overlay = overlay;
        self.overlay_query.clear();
        self.overlay_selected = 0;
    }

    fn handle_overlay_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.overlay = Overlay::None;
            }
            KeyCode::Enter => {
                self.confirm_overlay();
            }
            KeyCode::Backspace => {
                self.overlay_query.pop();
                self.overlay_selected = 0;
            }
            KeyCode::Down | KeyCode::Char('j')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    || matches!(key.code, KeyCode::Down) =>
            {
                self.overlay_selected = self.overlay_selected.saturating_add(1);
            }
            KeyCode::Up => {
                self.overlay_selected = self.overlay_selected.saturating_sub(1);
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.overlay_query.push(c);
                self.overlay_selected = 0;
            }
            _ => {}
        }
    }

    fn confirm_overlay(&mut self) {
        match self.overlay {
            Overlay::Palette => {
                let specs = self.palette_specs();
                let filtered = filter_commands(&specs, &self.overlay_query);
                if let Some(cmd) =
                    filtered.get(self.overlay_selected.min(filtered.len().saturating_sub(1)))
                {
                    let id = cmd.id;
                    self.overlay = Overlay::None;
                    self.run_command(id);
                }
            }
            Overlay::Goto => {
                if let Ok(line) = self.overlay_query.trim().parse::<usize>() {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.viewer.goto_line(line);
                    }
                    self.flash_toast(format!("Line {line}"));
                } else {
                    self.flash_toast("Enter a 1-based line number");
                }
                self.overlay = Overlay::None;
            }
            Overlay::Open => {
                let path = PathBuf::from(self.overlay_query.trim());
                self.overlay = Overlay::None;
                self.open_request(OpenRequest::path(path));
            }
            Overlay::Recent => {
                let items = self.filtered_recent();
                if let Some(entry) =
                    items.get(self.overlay_selected.min(items.len().saturating_sub(1)))
                {
                    let path = PathBuf::from(&entry.path);
                    let line = entry.line;
                    self.overlay = Overlay::None;
                    self.open_request(OpenRequest::path(path).with_line(line));
                } else {
                    self.overlay = Overlay::None;
                }
            }
            Overlay::None => {}
        }
    }

    fn palette_specs(&self) -> Vec<CommandSpec> {
        let mut specs = commands::commands().to_vec();
        specs.extend(self.extra_commands.iter().copied());
        specs
    }

    fn filtered_recent(&self) -> Vec<crate::session::RecentEntry> {
        self.session
            .recent
            .iter()
            .filter(|e| commands::fuzzy_match(&self.overlay_query, &e.path))
            .cloned()
            .collect()
    }

    pub fn run_command(&mut self, id: &str) {
        match id {
            "core.palette" => self.open_overlay(Overlay::Palette),
            "core.goto_line" => self.open_overlay(Overlay::Goto),
            "core.close_tab" => self.close_active_tab(),
            "core.open_file" => self.open_overlay(Overlay::Open),
            "core.recent" => self.open_overlay(Overlay::Recent),
            "core.restore_tab" => self.restore_closed_tab(),
            "core.quit" => {
                self.persist_if_needed();
                self.shutdown_viewers();
                self.should_quit = true;
            }
            "core.help" => self.show_help = true,
            "core.theme" => {
                let next = self.theme.name.next();
                self.theme = Theme::from_name(next);
            }
            "core.watch" => {
                let _ = self.watcher.toggle();
            }
            "core.wrap" => self.toggle_wrap(),
            "core.split" => self.toggle_split(),
            "core.split_focus" => {
                if self.split {
                    self.split_focus_right = !self.split_focus_right;
                }
            }
            "core.bookmark_toggle" => self.toggle_bookmark(),
            "core.bookmark_next" => self.jump_bookmark(true),
            "core.bookmark_prev" => self.jump_bookmark(false),
            "core.sidebar" | "nav.sidebar" => self.toggle_sidebar(),
            "core.history_back" => self.history_back(),
            "core.history_forward" => self.history_forward(),
            "core.edit_inline" => {
                let _ = self.active_tab_mut().map(DocumentTab::enter_edit_mode);
            }
            "core.edit_external" => self.request_external_edit(),
            "core.copy_selection" => {
                if let Some(text) = self.active_tab().and_then(|t| t.viewer.selection_text()) {
                    self.apply_action(ViewerAction::Copy {
                        label: "selection".into(),
                        text,
                    });
                }
            }
            other => self.dispatch_role_command(other),
        }
    }

    fn request_external_edit(&mut self) {
        if let Some(tab) = self.active_tab() {
            if tab.viewer.is_image() {
                self.flash_toast("Cannot edit binary image in text editor");
            } else if let Some(path) = tab.path.clone() {
                let line = tab.viewer.current_line();
                self.pending_external_edit = Some(ExternalEditRequest {
                    tab_idx: self.focused_tab_index(),
                    path,
                    line,
                });
            } else {
                let _ = self.active_tab_mut().map(DocumentTab::enter_edit_mode);
                self.flash_toast("Inline edit mode (stdin has no file on disk)");
            }
        }
    }

    fn toggle_sidebar(&mut self) {
        self.sidebar = !self.sidebar;
        if self.sidebar {
            self.ensure_sidebar();
            self.sidebar_focus = true;
            self.flash_toast("Sidebar: ON");
        } else {
            self.sidebar_focus = false;
            self.preview = None;
            self.flash_toast("Sidebar: OFF");
        }
    }

    fn ensure_sidebar(&mut self) {
        if self.nav_sidebar.is_some() {
            return;
        }
        let path = self
            .active_tab()
            .and_then(|t| t.path.clone())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        self.nav_sidebar = Some(NavSidebar::for_document(&path));
    }

    fn dispatch_role_command(&mut self, id: &str) {
        match id {
            "nav.tree" => {
                let root = self
                    .active_tab()
                    .and_then(|t| t.path.as_ref())
                    .and_then(|p| p.parent().map(PathBuf::from))
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_else(|| PathBuf::from("."));
                self.open_request(OpenRequest::directory(root));
            }
            "nav.fuzzy" => self.send_viewer_key(KeyCode::Char('/'), KeyModifiers::NONE),
            "nav.search" => self.send_viewer_key(KeyCode::Char('f'), KeyModifiers::NONE),
            "nav.outline" => self.send_viewer_key(KeyCode::Char('o'), KeyModifiers::NONE),
            "nav.preview" => self.send_viewer_key(KeyCode::Char('p'), KeyModifiers::NONE),
            "nav.git_refresh" => self.send_viewer_key(KeyCode::Char('g'), KeyModifiers::NONE),
            "nav.hidden" => self.send_viewer_key(KeyCode::Char('H'), KeyModifiers::NONE),
            "nav.ignored" => self.send_viewer_key(KeyCode::Char('i'), KeyModifiers::NONE),
            "diff.files" => self.open_overlay(Overlay::Open),
            "diff.git" => {
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let tab = DocumentTab::from_git(cwd);
                self.tabs.push(tab);
                self.active_tab = self.tabs.len() - 1;
            }
            "diff.blame" => {
                if let Some(path) = self.active_tab().and_then(|t| t.path.clone()) {
                    self.tabs.push(DocumentTab::from_blame(path));
                    self.active_tab = self.tabs.len() - 1;
                } else {
                    self.flash_toast("Blame needs a local file");
                }
            }
            "diff.history" => {
                if let Some(path) = self.active_tab().and_then(|t| t.path.clone()) {
                    self.tabs.push(DocumentTab::from_history(path, None));
                    self.active_tab = self.tabs.len() - 1;
                } else {
                    self.flash_toast("History needs a local file");
                }
            }
            "diff.toggle_orientation" => self.send_viewer_key(KeyCode::Tab, KeyModifiers::NONE),
            "diff.toggle_structural" => {
                self.send_viewer_key(KeyCode::Char('t'), KeyModifiers::NONE)
            }
            "diff.next_hunk" => self.send_viewer_key(KeyCode::Char('}'), KeyModifiers::NONE),
            "diff.prev_hunk" => self.send_viewer_key(KeyCode::Char('{'), KeyModifiers::NONE),
            "diff.toggle_fold" => self.send_viewer_key(KeyCode::Char('z'), KeyModifiers::NONE),
            "md.follow-link" => self.send_viewer_key(KeyCode::Enter, KeyModifiers::NONE),
            "md.history-back" => self.history_back(),
            "md.history-forward" => self.history_forward(),
            "md.raw-preview" => self.send_viewer_key(KeyCode::Char('r'), KeyModifiers::NONE),
            "md.fold-section" => self.send_viewer_key(KeyCode::Char('z'), KeyModifiers::NONE),
            "md.toggle-checkbox" => self.send_viewer_key(KeyCode::Char(' '), KeyModifiers::NONE),
            "md.footnote" => self.send_viewer_key(KeyCode::Char('f'), KeyModifiers::NONE),
            "md.frontmatter" => self.send_viewer_key(KeyCode::Char('F'), KeyModifiers::NONE),
            "md.export-html" => self.send_viewer_key(KeyCode::Char('x'), KeyModifiers::NONE),
            "md.export-pdf" => self.send_viewer_key(KeyCode::Char('X'), KeyModifiers::NONE),
            "md.copy-code" => self.send_viewer_key(KeyCode::Char('y'), KeyModifiers::NONE),
            "md.load-outside-image" => {
                self.send_viewer_key(KeyCode::Char('I'), KeyModifiers::SHIFT)
            }
            "md.render-diagram" => self.send_viewer_key(KeyCode::Char('d'), KeyModifiers::NONE),
            "docs.pdf.next-page" => self.send_viewer_key(KeyCode::Right, KeyModifiers::NONE),
            "docs.pdf.prev-page" => self.send_viewer_key(KeyCode::Left, KeyModifiers::NONE),
            "docs.pdf.toggle-mode" => self.send_viewer_key(KeyCode::Char('t'), KeyModifiers::NONE),
            "docs.sheet.next" => self.send_viewer_key(KeyCode::Tab, KeyModifiers::NONE),
            "docs.sheet.prev" => self.send_viewer_key(KeyCode::BackTab, KeyModifiers::SHIFT),
            "docs.search" => self.send_viewer_key(KeyCode::Char('/'), KeyModifiers::NONE),
            "data.transform" => self.send_viewer_key(KeyCode::Char('t'), KeyModifiers::NONE),
            "data.archive.open" => self.send_viewer_key(KeyCode::Enter, KeyModifiers::NONE),
            "data.sqlite.sql" => self.send_viewer_key(KeyCode::Char(':'), KeyModifiers::NONE),
            "data.env.reveal" => self.send_viewer_key(KeyCode::Char('v'), KeyModifiers::NONE),
            "data.hex.search" => self.send_viewer_key(KeyCode::Char('/'), KeyModifiers::NONE),
            "media.play_pause" => self.send_viewer_key(KeyCode::Char(' '), KeyModifiers::NONE),
            "media.storyboard" => self.send_viewer_key(KeyCode::Char('b'), KeyModifiers::NONE),
            "media.next_frame" => self.send_viewer_key(KeyCode::Char('n'), KeyModifiers::NONE),
            "media.prev_frame" => self.send_viewer_key(KeyCode::Char('N'), KeyModifiers::NONE),
            "media.stop" => self.send_viewer_key(KeyCode::Char('s'), KeyModifiers::NONE),
            "logs.follow" => self.send_viewer_key(KeyCode::Char(' '), KeyModifiers::NONE),
            "logs.filter" => self.send_viewer_key(KeyCode::Char('F'), KeyModifiers::NONE),
            "logs.fold" => self.send_viewer_key(KeyCode::Char('z'), KeyModifiers::NONE),
            "logs.json" => self.send_viewer_key(KeyCode::Char('J'), KeyModifiers::NONE),
            "logs.search" => self.send_viewer_key(KeyCode::Char('/'), KeyModifiers::NONE),
            "logs.browse" => self.send_viewer_key(KeyCode::Char('b'), KeyModifiers::NONE),
            "logs.copy" => self.send_viewer_key(KeyCode::Char('y'), KeyModifiers::NONE),
            other => self.flash_toast(format!("Command {other}")),
        }
    }

    fn send_viewer_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let theme = self.theme.clone();
        let key = KeyEvent::new(code, modifiers);
        let action = if self.sidebar_focus {
            self.ensure_sidebar();
            self.nav_sidebar
                .as_mut()
                .map(|s| s.handle_key_host(key, &theme))
                .unwrap_or(ViewerAction::None)
        } else if let Some(tab) = self.active_tab_mut() {
            tab.viewer.handle_key(key, &theme)
        } else {
            ViewerAction::None
        };
        if let Some(tab) = self.active_tab_mut() {
            tab.sync_markdown_source();
        }
        self.apply_action(action);
    }

    fn toggle_wrap(&mut self) {
        self.wrap = !self.wrap;
        self.apply_wrap();
        self.flash_toast(if self.wrap {
            "Word wrap: ON"
        } else {
            "Word wrap: OFF"
        });
    }

    fn apply_wrap(&mut self) {
        for tab in &mut self.tabs {
            tab.viewer.set_wrap(self.wrap);
            if let Some(ed) = tab.editor.as_mut() {
                ed.set_wrap(self.wrap);
            }
        }
    }

    fn toggle_split(&mut self) {
        self.split = !self.split;
        if self.split {
            self.split_tab = if self.tabs.len() > 1 {
                (self.active_tab + 1) % self.tabs.len()
            } else {
                self.active_tab
            };
            self.split_focus_right = false;
            self.flash_toast("Split: ON");
        } else {
            self.split_focus_right = false;
            self.flash_toast("Split: OFF");
        }
    }

    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            self.flash_toast("Bookmarks need a local file path");
            return;
        };
        let line = tab.viewer.current_line();
        let on = self.session.toggle_bookmark(&path, line);
        self.flash_toast(if on {
            format!("Bookmark + line {line}")
        } else {
            format!("Bookmark − line {line}")
        });
    }

    fn jump_bookmark(&mut self, next: bool) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            return;
        };
        let marks: Vec<usize> = self
            .session
            .bookmarks_for(&path)
            .into_iter()
            .map(|b| b.line)
            .collect();
        if marks.is_empty() {
            self.flash_toast("No bookmarks in this file");
            return;
        }
        let cur = tab.viewer.current_line();
        let target = if next {
            marks.iter().copied().find(|l| *l > cur).unwrap_or(marks[0])
        } else {
            marks
                .iter()
                .copied()
                .rev()
                .find(|l| *l < cur)
                .unwrap_or(*marks.last().unwrap())
        };
        if let Some(tab) = self.active_tab_mut() {
            tab.viewer.goto_line(target);
        }
        self.flash_toast(format!("Bookmark line {target}"));
    }

    fn close_active_tab(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        let idx = self.focused_tab_index();
        self.remember_active_position();
        let tab = self.tabs.remove(idx);
        if let Some(path) = &tab.path {
            self.session.push_closed(path, tab.viewer.current_line());
        }
        self.closed_tabs.push(tab);
        if self.tabs.is_empty() {
            self.persist_if_needed();
            self.should_quit = true;
            return;
        }
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        if self.split_tab >= self.tabs.len() {
            self.split_tab = self.tabs.len() - 1;
        }
        self.flash_toast("Tab closed (Ctrl-z restores)");
    }

    fn restore_closed_tab(&mut self) {
        if let Some(tab) = self.closed_tabs.pop() {
            if let Some(path) = &tab.path {
                self.watcher.add_path(path);
            }
            self.tabs.push(tab);
            self.active_tab = self.tabs.len() - 1;
            self.flash_toast("Restored closed tab");
            return;
        }
        if let Some(closed) = self.session.pop_closed() {
            self.open_request(OpenRequest::path(closed.path).with_line(closed.line));
            return;
        }
        self.flash_toast("No closed tab to restore");
    }

    fn switch_tab(&mut self, idx: usize) {
        self.remember_active_position();
        self.active_tab = idx;
        self.record_history();
    }

    fn record_history(&mut self) {
        let entry = HistoryEntry {
            tab_idx: self.active_tab,
            path: self.tabs.get(self.active_tab).and_then(|t| t.path.clone()),
            line: self
                .tabs
                .get(self.active_tab)
                .map(|t| t.viewer.current_line())
                .unwrap_or(1),
            anchor: None,
        };
        if self.history_idx + 1 < self.history.len() {
            self.history.truncate(self.history_idx + 1);
        }
        self.history.push(entry);
        self.history_idx = self.history.len().saturating_sub(1);
        if self.history.len() > 100 {
            self.history.remove(0);
            self.history_idx = self.history.len().saturating_sub(1);
        }
    }

    fn history_back(&mut self) {
        if self.history_idx == 0 || self.history.is_empty() {
            self.flash_toast("No earlier history");
            return;
        }
        self.history_idx -= 1;
        self.apply_history();
    }

    fn history_forward(&mut self) {
        if self.history_idx + 1 >= self.history.len() {
            self.flash_toast("No later history");
            return;
        }
        self.history_idx += 1;
        self.apply_history();
    }

    fn apply_history(&mut self) {
        let Some(entry) = self.history.get(self.history_idx).cloned() else {
            return;
        };
        if entry.tab_idx < self.tabs.len() {
            self.active_tab = entry.tab_idx;
        } else if let Some(path) = entry.path {
            self.open_request(OpenRequest::path(path).with_line(entry.line));
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.viewer.goto_line(entry.line);
            if let Some(anchor) = &entry.anchor {
                tab.viewer.goto_anchor(anchor);
            }
        }
    }

    fn remember_active_position(&mut self) {
        if let Some(tab) = self.tabs.get(self.active_tab)
            && let Some(path) = &tab.path
        {
            self.session.remember_position(
                path,
                tab.viewer.current_line(),
                tab.viewer.current_line(),
            );
            self.session.remember_open(path, tab.viewer.current_line());
        }
    }

    fn restore_positions(&mut self) {
        for tab in &mut self.tabs {
            if let Some(path) = tab.path.clone()
                && let Some(pos) = self.session.position_for(&path).cloned()
            {
                tab.viewer.goto_line(pos.line);
            }
        }
    }

    pub fn open_request(&mut self, req: OpenRequest) {
        if req.preview {
            match self.load_tab(&req) {
                Ok(tab) => {
                    self.preview = Some(tab);
                    self.sidebar = true;
                    self.ensure_sidebar();
                }
                Err(err) => self.flash_toast(err),
            }
            return;
        }
        self.preview = None;
        match self.load_tab(&req) {
            Ok(mut tab) => {
                if let Some(line) = req.line {
                    tab.viewer.goto_line(line);
                }
                if let Some(anchor) = &req.anchor {
                    tab.viewer.goto_anchor(anchor);
                }
                tab.viewer.set_wrap(self.wrap);
                if let Some(path) = &tab.path {
                    self.watcher.add_path(path);
                    self.session.remember_open(path, tab.viewer.current_line());
                }
                if req.new_tab || self.tabs.is_empty() {
                    self.tabs.push(tab);
                    self.active_tab = self.tabs.len() - 1;
                } else if let Some(slot) = self.tabs.get_mut(self.active_tab) {
                    *slot = tab;
                }
                self.record_history();
            }
            Err(err) => self.flash_toast(err),
        }
    }

    fn load_tab(&self, req: &OpenRequest) -> Result<DocumentTab, String> {
        match &req.source {
            DocSource::Path(path) => {
                if !path.exists() {
                    return Err(format!("File not found: {}", path.display()));
                }
                DocumentTab::from_file_with_limits(
                    path.clone(),
                    req.format,
                    self.picker.clone(),
                    self.full_width,
                    &self.limits,
                )
                .map_err(|e| e.to_string())
            }
            DocSource::Directory(path) => DocumentTab::from_file_with_limits(
                path.clone(),
                Some(crate::format::Format::Directory),
                self.picker.clone(),
                self.full_width,
                &self.limits,
            )
            .map_err(|e| e.to_string()),
            DocSource::Memory {
                title,
                bytes,
                base_dir,
            } => DocumentTab::from_stdin_bytes(
                bytes,
                req.format,
                base_dir.as_deref(),
                self.picker.clone(),
                self.full_width,
            )
            .map(|mut tab| {
                tab.title = title.clone();
                tab
            })
            .map_err(|e| e.to_string()),
            DocSource::Nested { archive, inner } => DocumentTab::from_nested(
                archive.clone(),
                inner,
                self.picker.clone(),
                self.full_width,
            ),
            DocSource::StdinSnapshot(bytes) => DocumentTab::from_stdin_bytes(
                bytes,
                req.format,
                None,
                self.picker.clone(),
                self.full_width,
            )
            .map_err(|e| e.to_string()),
            DocSource::StdinFollow | DocSource::Clipboard => {
                Err("this source is opened by main, not by a viewer action".into())
            }
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        if self.show_help {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.show_help = false;
            }
            return;
        }
        if self.overlay != Overlay::None {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.overlay = Overlay::None;
            }
            return;
        }

        if matches!(mouse.kind, MouseEventKind::Down(_))
            && mouse.row == self.last_tab_bar_y
            && self.tabs.len() > 1
        {
            for &(x0, x1, idx) in &self.tab_hitboxes {
                if mouse.column >= x0 && mouse.column < x1 && idx < self.tabs.len() {
                    self.switch_tab(idx);
                    return;
                }
            }
        }

        if self.sidebar
            && mouse.column >= self.last_sidebar_area.x
            && mouse.column < self.last_sidebar_area.x + self.last_sidebar_area.width
            && mouse.row >= self.last_sidebar_area.y
            && mouse.row < self.last_sidebar_area.y + self.last_sidebar_area.height
        {
            self.sidebar_focus = true;
            self.ensure_sidebar();
            let action = self
                .nav_sidebar
                .as_mut()
                .map(|s| s.handle_mouse_host(mouse, self.last_sidebar_area))
                .unwrap_or(ViewerAction::None);
            self.apply_action(action);
            return;
        } else if matches!(mouse.kind, MouseEventKind::Down(_)) {
            self.sidebar_focus = false;
        }

        if self.split
            && matches!(mouse.kind, MouseEventKind::Down(_))
            && mouse.column >= self.last_right_area.x
            && mouse.row >= self.last_right_area.y
        {
            self.split_focus_right = true;
        } else if self.split && matches!(mouse.kind, MouseEventKind::Down(_)) {
            self.split_focus_right = false;
        }

        let content_area = if self.split && self.split_focus_right {
            self.last_right_area
        } else {
            self.last_content_area
        };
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
            ViewerAction::Open(req) => {
                self.record_history();
                if req.anchor.is_some()
                    && let Some(entry) = self.history.last_mut()
                {
                    entry.anchor = req.anchor.clone();
                }
                self.open_request(req);
            }
            ViewerAction::OpenUrl(url) => match host::open_url(&url) {
                Ok(()) => self.flash_toast(format!("Opened {url}")),
                Err(err) => self.flash_toast(err),
            },
            ViewerAction::Jump { line, column: _ } => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.viewer.goto_line(line);
                }
            }
            ViewerAction::SetMarks(marks) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.viewer.set_marks(marks);
                }
            }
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
        let mut content_area = chunks[1];
        let status_area = chunks[2];

        self.last_tab_bar_y = top_area.y;
        self.render_top_bar(frame, top_area);

        if self.sidebar && content_area.width > 24 {
            let split = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(24), Constraint::Min(1)])
                .split(content_area);
            self.render_sidebar(frame, split[0]);
            content_area = split[1];
        }

        let theme = self.theme.clone();
        if self.md_live_preview && content_area.width > 20 {
            let panes = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(content_area);
            self.last_content_area = panes[0];
            self.last_right_area = panes[1];
            self.render_tab(frame, panes[0], self.active_tab, &theme);
            if let Some(preview) = self.md_preview.as_mut() {
                preview.render(frame, panes[1], &theme);
            }
        } else if self.preview.is_some() && content_area.width > 20 {
            self.last_content_area = content_area;
            self.last_right_area = Rect::default();
            if let Some(preview) = self.preview.as_mut() {
                preview.viewer.render(frame, content_area, &theme);
            }
        } else if self.split && content_area.width > 20 {
            let panes = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(content_area);
            self.last_content_area = panes[0];
            self.last_right_area = panes[1];
            self.render_tab(frame, panes[0], self.active_tab, &theme);
            let right = if self.split_tab < self.tabs.len() {
                self.split_tab
            } else {
                self.active_tab
            };
            self.render_tab(frame, panes[1], right, &theme);
        } else {
            self.last_content_area = content_area;
            self.last_right_area = Rect::default();
            let idx = self.active_tab;
            self.render_tab(frame, content_area, idx, &theme);
        }

        self.render_status_bar(frame, status_area);

        if self.show_help {
            self.render_help_overlay(frame, area);
        }
        if self.overlay != Overlay::None {
            self.render_prompt_overlay(frame, area);
        }
    }

    fn render_tab(&mut self, frame: &mut Frame, area: Rect, idx: usize, theme: &Theme) {
        if let Some(tab) = self.tabs.get_mut(idx) {
            let file_backed = tab.path.is_some();
            if let Some(editor) = tab.editor.as_mut() {
                editor.render(frame, area, theme, file_backed);
            } else {
                tab.viewer.render(frame, area, theme);
            }
        }
    }

    fn render_sidebar(&mut self, frame: &mut Frame, area: Rect) {
        self.last_sidebar_area = area;
        self.ensure_sidebar();
        let theme = self.theme.clone();
        if let Some(sidebar) = self.nav_sidebar.as_mut() {
            sidebar.render_themed(frame, area, &theme);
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
            self.tab_hitboxes
                .push((cursor_x, cursor_x.saturating_add(w), idx));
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
                spans.push(Span::styled(
                    "│",
                    Style::default().fg(theme.border).bg(theme.surface),
                ));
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

        let toast_text = self
            .current_toast()
            .map(|t| format!("  {t}"))
            .unwrap_or_default();
        let wrap_badge = if self.wrap { " wrap" } else { "" };

        let left_badge = format!(" {fmt_label} ");
        let left_body = format!(" {left_info}");
        let right_text = format!(
            "{right_info}{wrap_badge} │ {watch_badge} │ {} │ [?] help ",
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
            (
                "e / Ctrl-e",
                "Edit in $EDITOR (at line) / Built-in inline editor",
            ),
            (
                "T",
                "Cycle color theme (kitty / catppuccin / tokyo / light)",
            ),
            ("w", "Toggle live-reload file watching"),
            ("[ / ], Alt-1..9", "Switch between open file tabs"),
            (
                "1 .. 9",
                "Switch tabs (or fold depth 1..9 in JSON/YAML/TOML)",
            ),
            ("Ctrl-p", "Command palette"),
            ("Ctrl-g", "Go to line"),
            ("Ctrl-w", "Close tab"),
            ("Ctrl-o", "Open file"),
            ("Ctrl-r", "Recent files"),
            ("Ctrl-z", "Restore closed tab (undo stays in editor)"),
            ("Alt-z", "Toggle word wrap"),
            ("Ctrl-\\ / F6", "Split view / focus other pane"),
            ("Ctrl-b / Ctrl-n", "Toggle / next bookmark"),
            ("Alt-Left / Right", "History back / forward"),
            (
                "Mouse",
                "Scroll wheel, click tabs/ToC/CSV headers/tree nodes, drag to copy",
            ),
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

    fn render_prompt_overlay(&self, frame: &mut Frame, area: Rect) {
        let theme = &self.theme;
        let title = match self.overlay {
            Overlay::Palette => " Command palette ",
            Overlay::Goto => " Go to line ",
            Overlay::Open => " Open file ",
            Overlay::Recent => " Recent files ",
            Overlay::None => "",
        };
        let popup_w = 64u16
            .min(area.width.saturating_sub(4))
            .max(20)
            .min(area.width);
        let popup_h = 14u16
            .min(area.height.saturating_sub(2))
            .max(6)
            .min(area.height);
        let x = area.x + (area.width.saturating_sub(popup_w)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_h)) / 2;
        let modal = Rect::new(x, y, popup_w, popup_h);
        frame.render_widget(Clear, modal);
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(theme.active_border_style())
            .style(theme.base_style());
        let inner = block.inner(modal);
        frame.render_widget(block, modal);

        let mut lines = vec![Line::from(Span::styled(
            format!("> {}█", self.overlay_query),
            Style::default().fg(theme.fg).bg(theme.bg),
        ))];
        match self.overlay {
            Overlay::Palette => {
                let specs = self.palette_specs();
                let filtered = filter_commands(&specs, &self.overlay_query);
                for (i, cmd) in filtered
                    .iter()
                    .take(inner.height.saturating_sub(1) as usize)
                    .enumerate()
                {
                    let style = if i == self.overlay_selected {
                        theme.selection_style()
                    } else {
                        Style::default().fg(theme.fg).bg(theme.bg)
                    };
                    lines.push(Line::from(Span::styled(
                        format!(" {}  {}", cmd.title, cmd.keys),
                        style,
                    )));
                }
            }
            Overlay::Recent => {
                for (i, entry) in self
                    .filtered_recent()
                    .iter()
                    .take(inner.height.saturating_sub(1) as usize)
                    .enumerate()
                {
                    let style = if i == self.overlay_selected {
                        theme.selection_style()
                    } else {
                        Style::default().fg(theme.fg).bg(theme.bg)
                    };
                    lines.push(Line::from(Span::styled(
                        format!(" {}:{}", entry.path, entry.line),
                        style,
                    )));
                }
            }
            _ => {}
        }
        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), inner);
    }
}

// Silence unused import if marks are only used through ViewerAction.
#[allow(dead_code)]
fn _mark_ty(_: GutterMark) {}
