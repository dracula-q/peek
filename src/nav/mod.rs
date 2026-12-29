//! File tree, sidebar, fuzzy finder, project search and code outline.
//!
//! Integrator: add `pub mod nav;` to `src/lib.rs`, construct `NavViewer` for
//! `DocSource::Directory`, and map `NavAction` onto host open/preview/jump.
//! Ordinary file open must not construct this module.

pub mod action;
pub mod cmds;
pub mod fuzzy;
pub mod gitignore;
pub mod gitstatus;
pub mod limits;
pub mod palette;
pub mod pathutil;
pub mod preview;
pub mod search;
pub mod symbols;
pub mod tree;
pub mod ui;
pub mod walk;

use std::path::{Path, PathBuf};

use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;

use crate::commands::CommandSpec;
use crate::format::Format;
use crate::open::{DocSource, OpenRequest};
use crate::theme::Theme;
use crate::viewers::ViewerAction;

pub use action::NavAction;
pub use cmds::{NavCommand, nav_commands};
pub use fuzzy::{fuzzy_match, fuzzy_score, rank};
pub use gitignore::IgnoreIndex;
pub use gitstatus::{GitMark, GitStatusMap, load_git_status, parse_porcelain_z};
pub use pathutil::find_project_root;
pub use preview::{Preview, load_preview};
pub use search::{SearchHit, SearchOptions, SearchResult, search_project};
pub use symbols::{
    Outline, OutlineBackend, Symbol, SymbolLang, extract_outline, extract_outline_from_path,
    extract_symbols, extract_symbols_from_path, extract_symbols_heuristic, language_for_path,
};
pub use tree::FileTree;
pub use ui::{NavSidebar, NavViewer};
pub use walk::{WalkOptions, index_files, list_children};

/// Host palette entries for this role.
pub fn commands() -> &'static [CommandSpec] {
    // Built from nav_commands(); kept in a static via the table below so the
    // integrator can concatenate slices.
    &COMMANDS
}

static COMMANDS: [CommandSpec; 9] = [
    CommandSpec {
        id: "nav.tree",
        title: "Open file tree",
        keys: "peek .",
    },
    CommandSpec {
        id: "nav.sidebar",
        title: "Toggle file sidebar",
        keys: "palette",
    },
    CommandSpec {
        id: "nav.fuzzy",
        title: "Fuzzy find file",
        keys: "/",
    },
    CommandSpec {
        id: "nav.search",
        title: "Search project",
        keys: "f",
    },
    CommandSpec {
        id: "nav.outline",
        title: "Code outline",
        keys: "o",
    },
    CommandSpec {
        id: "nav.preview",
        title: "Toggle instant preview",
        keys: "p",
    },
    CommandSpec {
        id: "nav.git_refresh",
        title: "Refresh git status",
        keys: "g",
    },
    CommandSpec {
        id: "nav.hidden",
        title: "Toggle hidden files",
        keys: "H",
    },
    CommandSpec {
        id: "nav.ignored",
        title: "Toggle ignored files",
        keys: "i",
    },
];

/// True when `path` should open the directory viewer (`peek .`, `peek DIR`).
pub fn is_directory_arg(path: &Path) -> bool {
    path.is_dir()
}

pub fn palette_from_theme(theme: &Theme) -> palette::NavPalette {
    palette::NavPalette {
        bg: theme.bg,
        fg: theme.fg,
        muted: theme.muted,
        border: theme.border,
        accent: theme.accent,
        selection_bg: theme.selection_bg,
        selection_fg: theme.selection_fg,
        search_bg: theme.search_bg,
        search_fg: theme.search_fg,
        success: theme.success,
        warning: theme.warning,
        error: theme.error,
        info: theme.info,
    }
}

/// Map a nav action onto the shared open request. Copy/Status stay with the host.
pub fn action_to_open(action: &NavAction) -> Option<OpenRequest> {
    match action {
        NavAction::OpenPath {
            path,
            line,
            column,
            preview,
            new_tab,
        } => {
            let mut req = if path.is_dir() {
                OpenRequest::directory(path)
            } else {
                OpenRequest::path(path)
            };
            req.line = *line;
            req.column = *column;
            req.preview = *preview;
            req.new_tab = *new_tab;
            if *preview {
                req.new_tab = false;
            }
            Some(req)
        }
        NavAction::Jump { path, line, column } => {
            let mut req = OpenRequest::path(path).with_line(*line);
            req.column = *column;
            req.new_tab = false;
            Some(req)
        }
        _ => None,
    }
}

/// Map a nav action onto the host `ViewerAction`. Cross-file jumps become `Open`.
pub fn action_to_viewer(action: NavAction) -> ViewerAction {
    match action {
        NavAction::None => ViewerAction::None,
        NavAction::Copy { label, text } => ViewerAction::Copy { label, text },
        NavAction::Status(msg) => ViewerAction::Status(msg),
        NavAction::Jump { path, line, column } => {
            let mut req = OpenRequest::path(path).with_line(line);
            req.column = column;
            req.new_tab = true;
            ViewerAction::Open(req)
        }
        other => action_to_open(&other)
            .map(ViewerAction::Open)
            .unwrap_or(ViewerAction::None),
    }
}

/// Open request for `peek DIR`.
pub fn directory_request(path: impl Into<PathBuf>) -> OpenRequest {
    OpenRequest {
        source: DocSource::Directory(path.into()),
        format: Some(Format::Directory),
        line: None,
        column: None,
        anchor: None,
        new_tab: true,
        preview: false,
    }
}

impl NavViewer {
    /// Drop-in constructor matching the current `DirViewer::new` stub.
    pub fn new(root: &Path) -> Self {
        Self::open_directory(root)
    }

    pub fn handle_key_themed(&mut self, key: KeyEvent, _theme: &Theme) -> NavAction {
        self.handle_key(key)
    }

    pub fn handle_mouse_area(&mut self, mouse: MouseEvent, area: Rect) -> NavAction {
        self.handle_mouse(mouse, area)
    }

    pub fn render_themed(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let pal = palette_from_theme(theme);
        self.render(frame, area, &pal);
    }

    /// Same signature as the host stub viewer.
    pub fn handle_key_host(&mut self, key: KeyEvent, theme: &Theme) -> ViewerAction {
        action_to_viewer(self.handle_key_themed(key, theme))
    }

    pub fn handle_mouse_host(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        action_to_viewer(self.handle_mouse(mouse, area))
    }
}

impl NavSidebar {
    pub fn render_themed(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let pal = palette_from_theme(theme);
        self.render(frame, area, &pal);
    }

    pub fn handle_key_host(&mut self, key: KeyEvent, theme: &Theme) -> ViewerAction {
        action_to_viewer(self.viewer.handle_key_themed(key, theme))
    }

    pub fn handle_mouse_host(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        action_to_viewer(self.viewer.handle_mouse(mouse, area))
    }
}
