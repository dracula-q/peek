pub mod checkbox;
pub mod diagrams;
pub mod export;
pub mod frontmatter;
pub mod images;
pub mod layout;
pub mod links;
pub mod mermaid;
pub mod parser;
pub mod preview;
pub mod safety;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect, Size};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui_image::picker::Picker;
use ratatui_image::sliced::{SignedPosition, SlicedImage};
use unicode_width::UnicodeWidthStr;

use crate::commands::CommandSpec;
use crate::open::OpenRequest;
use crate::theme::{Theme, ThemeName};
use crate::viewers::ViewerAction;
use crate::viewers::text::highlight_line_in_place;

use self::checkbox::{safe_write_if_unchanged, toggle_task_at};
use self::diagrams::DiagramCache;
use self::export::{
    default_export_path, export_html_document, export_pdf_from_html, write_export_file,
};
use self::images::{ImageManager, image_awaits_outside_consent};
use self::layout::{LayoutOptions, LayoutResult, build_layout_ex, truncate_display};
use self::links::{
    HitKind, ResolvedLink, heading_matches_anchor, hit_test_line, open_http_url, resolve_link,
};
use self::parser::{ParsedMarkdown, parse_markdown};
use self::safety::{MAX_MARKDOWN_BYTES, truncate_markdown};

pub use preview::MarkdownPreview;

/// Pending host action. Until the integrator maps this onto `ViewerAction::Open` /
/// `ViewerAction::OpenUrl`, local files open inside this viewer and http(s) uses the
/// system browser on explicit click/Enter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdPendingNav {
    OpenLocal {
        path: PathBuf,
        anchor: Option<String>,
        new_tab: bool,
    },
    OpenUrl {
        url: String,
    },
}

#[derive(Debug, Clone)]
struct HistEntry {
    path: Option<PathBuf>,
    source: String,
    base_dir: Option<PathBuf>,
    scroll_y: usize,
}

pub fn commands() -> &'static [CommandSpec] {
    &[
        CommandSpec {
            id: "md.follow-link",
            title: "Markdown: follow link",
            keys: "Enter / click",
        },
        CommandSpec {
            id: "md.history-back",
            title: "Markdown: history back",
            keys: "Alt+Left",
        },
        CommandSpec {
            id: "md.history-forward",
            title: "Markdown: history forward",
            keys: "Alt+Right",
        },
        CommandSpec {
            id: "md.raw-preview",
            title: "Markdown: toggle raw/preview",
            keys: "r",
        },
        CommandSpec {
            id: "md.fold-section",
            title: "Markdown: fold section",
            keys: "z",
        },
        CommandSpec {
            id: "md.toggle-checkbox",
            title: "Markdown: toggle checkbox",
            keys: "Space",
        },
        CommandSpec {
            id: "md.footnote",
            title: "Markdown: open footnote",
            keys: "f",
        },
        CommandSpec {
            id: "md.frontmatter",
            title: "Markdown: toggle YAML frontmatter",
            keys: "F",
        },
        CommandSpec {
            id: "md.export-html",
            title: "Markdown: export HTML",
            keys: "x",
        },
        CommandSpec {
            id: "md.export-pdf",
            title: "Markdown: export PDF",
            keys: "X",
        },
        CommandSpec {
            id: "md.copy-code",
            title: "Markdown: copy code block",
            keys: "y / click [y] copy",
        },
        CommandSpec {
            id: "md.load-outside-image",
            title: "Markdown: load image outside document directory",
            keys: "I",
        },
        CommandSpec {
            id: "md.render-diagram",
            title: "Markdown: render selected diagram",
            keys: "d / click diagram header",
        },
    ]
}

pub struct MarkdownViewer {
    doc: ParsedMarkdown,
    images: ImageManager,
    diagrams: DiagramCache,
    layout: LayoutResult,
    cached_layout_key: Option<(usize, bool, ThemeName, u64)>,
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
    source: String,
    source_path: Option<PathBuf>,
    base_dir: Option<PathBuf>,
    raw_mode: bool,
    preview_mode: bool,
    host_handles_nav: bool,
    collapsed: HashSet<usize>,
    rendered_diagrams: HashSet<usize>,
    frontmatter_collapsed: bool,
    footnote_popup: Option<String>,
    history_back: Vec<HistEntry>,
    history_forward: Vec<HistEntry>,
    pending_nav: Option<MdPendingNav>,
    pending_anchor: Option<String>,
    layout_epoch: u64,
    focused_link: Option<String>,
}

impl MarkdownViewer {
    pub fn new(content: &str, base_dir: Option<&Path>, picker: Picker, full_width: bool) -> Self {
        let content = truncate_markdown(content);
        let doc = parse_markdown(content);
        let mut images = ImageManager::new(picker);
        images.load_all(&doc.images, base_dir);
        let show_toc = doc.toc.len() >= 2;
        Self {
            doc,
            images,
            diagrams: DiagramCache::new(),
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
            source: content.to_string(),
            source_path: None,
            base_dir: base_dir.map(Path::to_path_buf),
            raw_mode: false,
            preview_mode: false,
            host_handles_nav: true,
            collapsed: HashSet::new(),
            rendered_diagrams: HashSet::new(),
            frontmatter_collapsed: false,
            footnote_popup: None,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            pending_nav: None,
            pending_anchor: None,
            layout_epoch: 1,
            focused_link: None,
        }
    }

    pub fn new_with_path(content: &str, path: &Path, picker: Picker, full_width: bool) -> Self {
        let mut viewer = Self::new(content, path.parent(), picker, full_width);
        viewer.source_path = Some(path.to_path_buf());
        viewer
    }

    pub fn set_source_path(&mut self, path: PathBuf) {
        self.base_dir = path.parent().map(Path::to_path_buf);
        self.source_path = Some(path);
    }

    pub fn set_host_handles_nav(&mut self, enabled: bool) {
        self.host_handles_nav = enabled;
    }

    pub fn set_preview_mode(&mut self, enabled: bool) {
        self.preview_mode = enabled;
        if enabled {
            self.show_toc = false;
        }
    }

    pub fn take_pending_nav(&mut self) -> Option<MdPendingNav> {
        self.pending_nav.take()
    }

    pub fn has_history_back(&self) -> bool {
        !self.history_back.is_empty()
    }

    pub fn has_history_forward(&self) -> bool {
        !self.history_forward.is_empty()
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    pub fn raw_mode(&self) -> bool {
        self.raw_mode
    }

    pub fn reload(&mut self, content: &str, base_dir: Option<&Path>) {
        let content = truncate_markdown(content);
        self.source = content.to_string();
        if let Some(dir) = base_dir {
            self.base_dir = Some(dir.to_path_buf());
        }
        self.doc = parse_markdown(content);
        self.images
            .load_all(&self.doc.images, self.base_dir.as_deref());
        self.diagrams.reset();
        self.rendered_diagrams.clear();
        self.invalidate_layout();
        if self.toc_selected >= self.doc.toc.len() {
            self.toc_selected = self.doc.toc.len().saturating_sub(1);
        }
        if let Some(img_idx) = self.inspecting_image
            && img_idx >= self.doc.images.len()
        {
            self.inspecting_image = None;
        }
        self.collapsed.retain(|idx| *idx < self.doc.toc.len());
    }

    pub fn is_capturing_input(&self) -> bool {
        self.search_mode || self.inspecting_image.is_some() || self.footnote_popup.is_some()
    }

    pub fn parsed(&self) -> &ParsedMarkdown {
        &self.doc
    }

    pub fn tick(&mut self) {
        // Diagrams and formulas render only after an explicit user action.
    }

    pub fn diagram_is_idle(&self, idx: usize) -> bool {
        matches!(self.diagrams.status(idx), diagrams::DiagramStatus::Idle)
    }

    pub fn shutdown(&mut self) {
        self.diagrams.cleanup();
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        let target = line_1based.saturating_sub(1);
        self.scroll_y = target.min(self.max_scroll());
        self.sync_toc_to_scroll();
    }

    pub fn goto_anchor(&mut self, name: &str) -> bool {
        if let Some(idx) = self
            .doc
            .toc
            .iter()
            .position(|item| heading_matches_anchor(&item.slug, &item.text, name))
        {
            self.unfold_heading(idx);
            self.invalidate_layout();
            self.toc_selected = idx;
            self.pending_anchor = Some(name.to_string());
            self.apply_pending_anchor();
            return true;
        }
        if let Some(note) = self.doc.footnotes.iter().find(|n| {
            n.label == name
                || format!("fn-{0}", n.label) == name
                || format!("^{0}", n.label) == name
        }) {
            self.footnote_popup = Some(note.label.clone());
            return true;
        }
        false
    }

    fn apply_pending_anchor(&mut self) {
        let Some(name) = self.pending_anchor.clone() else {
            return;
        };
        let Some(idx) = self
            .doc
            .toc
            .iter()
            .position(|item| heading_matches_anchor(&item.slug, &item.text, &name))
        else {
            self.pending_anchor = None;
            return;
        };
        if self.cached_layout_key.is_none() || self.layout.heading_lines.len() != self.doc.toc.len()
        {
            return;
        }
        if let Some(&line) = self.layout.heading_lines.get(idx) {
            self.scroll_y = line.min(self.max_scroll());
            self.toc_selected = idx;
            self.pending_anchor = None;
        }
    }

    fn invalidate_layout(&mut self) {
        self.cached_layout_key = None;
        self.layout_epoch = self.layout_epoch.wrapping_add(1);
    }

    fn unfold_heading(&mut self, toc_idx: usize) {
        self.collapsed.remove(&toc_idx);
        if let Some(item) = self.doc.toc.get(toc_idx) {
            let level = item.level;
            for i in (0..toc_idx).rev() {
                if let Some(prev) = self.doc.toc.get(i)
                    && prev.level < level
                {
                    self.collapsed.remove(&i);
                }
            }
        }
    }

    fn ensure_layout(&mut self, doc_width: usize, theme: &Theme) {
        let key = (doc_width, self.full_width, theme.name, self.layout_epoch);
        if self.cached_layout_key != Some(key) {
            if self.raw_mode {
                self.layout = raw_layout(&self.source, doc_width, theme);
            } else {
                self.layout = build_layout_ex(
                    &self.doc,
                    &self.images,
                    doc_width,
                    self.full_width,
                    theme,
                    LayoutOptions {
                        collapsed: &self.collapsed,
                        frontmatter_collapsed: self.frontmatter_collapsed,
                        diagrams: Some(&self.diagrams),
                        rendered_diagrams: Some(&self.rendered_diagrams),
                    },
                );
            }
            self.cached_layout_key = Some(key);
            self.apply_pending_anchor();
            let max_scroll = self.max_scroll();
            self.scroll_y = self.scroll_y.min(max_scroll);
            if !self.search_query.is_empty() {
                self.recompute_matches(false);
            }
            self.sync_toc_to_scroll();
        }
    }

    fn nearest_diagram(&self) -> Option<usize> {
        let vh = (self.last_doc_area.height as usize).max(1);
        let mid = self.scroll_y + vh / 3;
        for &(idx, start, end) in &self.layout.diagram_ranges {
            if end >= self.scroll_y && start <= self.scroll_y + vh {
                return Some(idx);
            }
        }
        self.layout
            .diagram_ranges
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

    fn toggle_diagram_render(&mut self, idx: usize) -> ViewerAction {
        if idx >= self.doc.diagrams.len() {
            return ViewerAction::Status("No diagram in document".to_string());
        }
        if self.rendered_diagrams.contains(&idx) {
            self.rendered_diagrams.remove(&idx);
            self.invalidate_layout();
            return ViewerAction::Status("diagram: source".to_string());
        }
        if let Some(diag) = self.doc.diagrams.get(idx).cloned() {
            self.diagrams.ensure(idx, &diag);
        }
        match self.diagrams.status(idx) {
            diagrams::DiagramStatus::Ready => {
                self.rendered_diagrams.insert(idx);
                self.invalidate_layout();
                ViewerAction::Status("diagram: rendered".to_string())
            }
            diagrams::DiagramStatus::Failed(reason) => {
                self.invalidate_layout();
                ViewerAction::Status(reason)
            }
            diagrams::DiagramStatus::Idle => ViewerAction::Status("diagram: source".to_string()),
        }
    }

    fn render_nearest_diagram(&mut self) -> ViewerAction {
        if self.doc.diagrams.is_empty() {
            return ViewerAction::Status("No diagram in document".to_string());
        }
        let Some(idx) = self.nearest_diagram() else {
            return ViewerAction::Status("No diagram in view".to_string());
        };
        self.toggle_diagram_render(idx)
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

    fn load_outside_image(&mut self, idx: usize) -> ViewerAction {
        let Some(img) = self.doc.images.get(idx).cloned() else {
            return ViewerAction::Status("No images in document".to_string());
        };
        match self.images.get(idx) {
            Some(entry) if image_awaits_outside_consent(entry) => {}
            Some(images::ImageEntry::Loaded { .. }) => {
                return ViewerAction::Status("image already loaded".to_string());
            }
            _ => {
                return ViewerAction::Status(
                    "this image is not waiting for outside-directory consent".to_string(),
                );
            }
        }
        match self
            .images
            .load_outside_with_consent(idx, &img, self.base_dir.as_deref())
        {
            Ok(()) => {
                self.invalidate_layout();
                match self.images.get(idx) {
                    Some(images::ImageEntry::Loaded { resolved_path, .. }) => ViewerAction::Status(
                        format!("loaded outside image {}", resolved_path.display()),
                    ),
                    Some(images::ImageEntry::Missing { reason, .. }) => {
                        ViewerAction::Status(format!("outside image not loaded: {reason}"))
                    }
                    _ => ViewerAction::Status("outside image load finished".to_string()),
                }
            }
            Err(err) => ViewerAction::Status(err),
        }
    }

    fn nearest_image(&self) -> Option<usize> {
        if self.doc.images.is_empty() {
            return None;
        }
        let vh = (self.last_doc_area.height as usize).max(1);
        let view_end = self.scroll_y + vh;
        // First check visible lines
        for line in self.layout.lines.iter().skip(self.scroll_y).take(vh) {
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
            .or(Some(0))
    }

    fn active_link_in_view(&self) -> Option<&str> {
        if let Some(url) = self.focused_link.as_deref() {
            return Some(url);
        }
        let vh = (self.last_doc_area.height as usize).max(1);
        self.layout
            .lines
            .iter()
            .skip(self.scroll_y)
            .take(vh)
            .find_map(|rl| rl.link_url.as_deref())
    }

    fn current_hist(&self) -> HistEntry {
        HistEntry {
            path: self.source_path.clone(),
            source: self.source.clone(),
            base_dir: self.base_dir.clone(),
            scroll_y: self.scroll_y,
        }
    }

    fn push_history(&mut self) {
        self.history_back.push(self.current_hist());
        if self.history_back.len() > 64 {
            self.history_back.remove(0);
        }
        self.history_forward.clear();
    }

    fn restore_hist(&mut self, entry: HistEntry) {
        self.source_path = entry.path;
        self.base_dir = entry.base_dir;
        self.source = entry.source.clone();
        self.doc = parse_markdown(&entry.source);
        self.images
            .load_all(&self.doc.images, self.base_dir.as_deref());
        self.diagrams.reset();
        self.rendered_diagrams.clear();
        self.invalidate_layout();
        self.scroll_y = entry.scroll_y;
        self.show_toc = self.doc.toc.len() >= 2 && !self.preview_mode;
    }

    fn history_back(&mut self) -> ViewerAction {
        let Some(prev) = self.history_back.pop() else {
            return ViewerAction::Status("Markdown history: start".to_string());
        };
        self.history_forward.push(self.current_hist());
        self.restore_hist(prev);
        ViewerAction::Status("Markdown history: back".to_string())
    }

    fn history_forward(&mut self) -> ViewerAction {
        let Some(next) = self.history_forward.pop() else {
            return ViewerAction::Status("Markdown history: end".to_string());
        };
        self.history_back.push(self.current_hist());
        self.restore_hist(next);
        ViewerAction::Status("Markdown history: forward".to_string())
    }

    fn follow_url(&mut self, url: &str) -> ViewerAction {
        match resolve_link(url, self.base_dir.as_deref(), self.source_path.as_deref()) {
            ResolvedLink::Anchor { name } => {
                self.push_history();
                if self.goto_anchor(&name) {
                    ViewerAction::Status(format!("#{name}"))
                } else {
                    ViewerAction::Status(format!("anchor not found: #{name}"))
                }
            }
            ResolvedLink::Http { url } => {
                self.pending_nav = Some(MdPendingNav::OpenUrl { url: url.clone() });
                if self.host_handles_nav {
                    return ViewerAction::OpenUrl(url);
                }
                match open_http_url(&url) {
                    Ok(()) => ViewerAction::Status(format!("opened {url}")),
                    Err(err) => ViewerAction::Status(err),
                }
            }
            ResolvedLink::Local { path, anchor } => {
                self.pending_nav = Some(MdPendingNav::OpenLocal {
                    path: path.clone(),
                    anchor: anchor.clone(),
                    new_tab: true,
                });
                if self.host_handles_nav {
                    let mut req = OpenRequest::path(path);
                    req.new_tab = true;
                    if let Some(anchor) = anchor {
                        req = req.with_anchor(anchor);
                    }
                    return ViewerAction::Open(req);
                }
                self.open_local_in_viewer(&path, anchor.as_deref())
            }
            ResolvedLink::Rejected { reason } => ViewerAction::Status(reason),
        }
    }

    fn open_local_in_viewer(&mut self, path: &Path, anchor: Option<&str>) -> ViewerAction {
        if !path.exists() {
            return ViewerAction::Status(format!("not found: {}", path.display()));
        }
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) => return ViewerAction::Status(format!("stat failed: {e}")),
        };
        if meta.file_type().is_symlink() {
            return ViewerAction::Status(
                "refusing to follow a symlink from the document".to_string(),
            );
        }
        if !meta.is_file() {
            return ViewerAction::Status("linked path is not a regular file".to_string());
        }
        if meta.len() as usize > MAX_MARKDOWN_BYTES {
            return ViewerAction::Status("linked file exceeds 16 MiB".to_string());
        }
        let content = match fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) => return ViewerAction::Status(format!("read failed: {e}")),
        };
        self.push_history();
        self.source_path = Some(path.to_path_buf());
        self.base_dir = path.parent().map(Path::to_path_buf);
        self.reload(&content, self.base_dir.clone().as_deref());
        self.scroll_y = 0;
        if let Some(anchor) = anchor {
            let _ = self.goto_anchor(anchor);
        }
        ViewerAction::Status(format!("opened {}", path.display()))
    }

    fn toggle_checkbox(&mut self, task_idx: usize) -> ViewerAction {
        let Some(task) = self.doc.tasks.get(task_idx).cloned() else {
            return ViewerAction::Status("checkbox not found".to_string());
        };
        let new_source = match toggle_task_at(&self.source, &task, Some(task_idx)) {
            Ok(s) => s,
            Err(e) => return ViewerAction::Status(e),
        };
        if let Some(path) = self.source_path.clone() {
            match safe_write_if_unchanged(&path, &self.source, &new_source) {
                Ok(()) => {
                    self.reload(&new_source, self.base_dir.clone().as_deref());
                    ViewerAction::Status("checkbox saved".to_string())
                }
                Err(e) => ViewerAction::Status(e),
            }
        } else {
            self.reload(&new_source, self.base_dir.clone().as_deref());
            ViewerAction::Status(
                "checkbox updated in memory (no file path; integrator should call set_source_path)"
                    .to_string(),
            )
        }
    }

    fn toggle_nearest_checkbox(&mut self) -> ViewerAction {
        let vh = (self.last_doc_area.height as usize).max(1);
        for line in self.layout.lines.iter().skip(self.scroll_y).take(vh) {
            if let Some(hit) = line
                .hits
                .iter()
                .find(|h| matches!(h.kind, HitKind::Checkbox { .. }))
                && let HitKind::Checkbox { task_idx } = hit.kind
            {
                return self.toggle_checkbox(task_idx);
            }
        }
        ViewerAction::Status("no checkbox in view".to_string())
    }

    fn toggle_fold_current(&mut self) -> ViewerAction {
        if self.doc.toc.is_empty() {
            return ViewerAction::Status("no sections to fold".to_string());
        }
        let idx = self.toc_selected.min(self.doc.toc.len() - 1);
        if !self.collapsed.insert(idx) {
            self.collapsed.remove(&idx);
        }
        self.invalidate_layout();
        ViewerAction::Status(if self.collapsed.contains(&idx) {
            "section folded".to_string()
        } else {
            "section expanded".to_string()
        })
    }

    fn open_nearest_footnote(&mut self) -> ViewerAction {
        let vh = (self.last_doc_area.height as usize).max(1);
        for line in self.layout.lines.iter().skip(self.scroll_y).take(vh) {
            if let Some(HitKind::Footnote(label)) = line.hits.iter().find_map(|h| match &h.kind {
                HitKind::Footnote(label) => Some(HitKind::Footnote(label.clone())),
                _ => None,
            }) {
                self.footnote_popup = Some(label.clone());
                return ViewerAction::None;
            }
        }
        if let Some(first) = self.doc.footnotes.first() {
            self.footnote_popup = Some(first.label.clone());
            return ViewerAction::None;
        }
        ViewerAction::Status("no footnotes".to_string())
    }

    fn follow_focused_or_first_link(&mut self) -> ViewerAction {
        if let Some(url) = self.focused_link.clone() {
            return self.follow_url(&url);
        }
        if let Some(url) = self.active_link_in_view().map(ToString::to_string) {
            return self.follow_url(&url);
        }
        ViewerAction::Status("no link in view".to_string())
    }

    fn export_html(&mut self) -> ViewerAction {
        let title = self
            .source_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("document");
        let html = export_html_document(&self.doc, title);
        let path = default_export_path(self.source_path.as_deref(), "html");
        match write_export_file(&path, &html) {
            Ok(()) => ViewerAction::Status(format!("HTML exported: {}", path.display())),
            Err(e) => ViewerAction::Status(e),
        }
    }

    fn export_pdf(&mut self) -> ViewerAction {
        let title = self
            .source_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("document");
        let html = export_html_document(&self.doc, title);
        let html_path = default_export_path(self.source_path.as_deref(), "html");
        if let Err(e) = write_export_file(&html_path, &html) {
            return ViewerAction::Status(e);
        }
        let pdf_path = default_export_path(self.source_path.as_deref(), "pdf");
        match export_pdf_from_html(&html_path, &pdf_path) {
            Ok(tool) => {
                ViewerAction::Status(format!("PDF exported via {tool}: {}", pdf_path.display()))
            }
            Err(e) => ViewerAction::Status(e),
        }
    }

    fn handle_hit(&mut self, kind: HitKind) -> ViewerAction {
        match kind {
            HitKind::Link(url) => {
                self.focused_link = Some(url.clone());
                self.follow_url(&url)
            }
            HitKind::Footnote(label) => {
                self.footnote_popup = Some(label);
                ViewerAction::None
            }
            HitKind::Checkbox { task_idx } => self.toggle_checkbox(task_idx),
            HitKind::CopyCode { block_idx } => {
                if let Some(cb) = self.doc.code_blocks.get(block_idx) {
                    let label = if cb.lang.is_empty() {
                        format!("code block #{}", block_idx + 1)
                    } else {
                        format!("{} code block", cb.lang)
                    };
                    ViewerAction::Copy {
                        label,
                        text: cb.code.clone(),
                    }
                } else {
                    ViewerAction::Status("No code block to copy".to_string())
                }
            }
            HitKind::FoldHeading { toc_idx } => {
                if !self.collapsed.insert(toc_idx) {
                    self.collapsed.remove(&toc_idx);
                }
                self.toc_selected = toc_idx;
                self.invalidate_layout();
                ViewerAction::None
            }
            HitKind::FrontmatterToggle => {
                self.frontmatter_collapsed = !self.frontmatter_collapsed;
                self.invalidate_layout();
                ViewerAction::None
            }
            HitKind::DiagramToggle { diagram_idx } => self.toggle_diagram_render(diagram_idx),
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if self.footnote_popup.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('f') | KeyCode::Char('q') => {
                    self.footnote_popup = None;
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        if self.inspecting_image.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Char('i') | KeyCode::Char('q') | KeyCode::Enter => {
                    self.inspecting_image = None;
                }
                KeyCode::Char('I') => {
                    if let Some(idx) = self.inspecting_image {
                        return self.load_outside_image(idx);
                    }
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

        if key.modifiers.contains(KeyModifiers::ALT) {
            match key.code {
                KeyCode::Left => return self.history_back(),
                KeyCode::Right => return self.history_forward(),
                _ => {}
            }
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
                    self.unfold_heading(self.toc_selected);
                    if let Some(&target_line) = self.layout.heading_lines.get(self.toc_selected) {
                        self.scroll_y = target_line.min(self.max_scroll());
                    }
                    self.invalidate_layout();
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
                    self.invalidate_layout();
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
                self.invalidate_layout();
            }
            (KeyCode::Tab, KeyModifiers::NONE) => {
                if self.doc.toc.is_empty() {
                    return ViewerAction::Status("No headings in document".to_string());
                }
                if !self.show_toc {
                    self.show_toc = true;
                    self.toc_focused = true;
                    self.invalidate_layout();
                } else {
                    self.toc_focused = !self.toc_focused;
                }
            }
            (KeyCode::Char('W'), _) => {
                self.full_width = !self.full_width;
                self.invalidate_layout();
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
            (KeyCode::Char('I'), _) => {
                if let Some(idx) = self.nearest_image() {
                    return self.load_outside_image(idx);
                }
                return ViewerAction::Status("No images in document".to_string());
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
                self.focused_link = None;
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                self.raw_mode = !self.raw_mode;
                self.invalidate_layout();
                return ViewerAction::Status(if self.raw_mode {
                    "Markdown: raw".to_string()
                } else {
                    "Markdown: preview".to_string()
                });
            }
            (KeyCode::Char('z'), KeyModifiers::NONE) => {
                return self.toggle_fold_current();
            }
            (KeyCode::Char('Z'), _) => {
                if self.collapsed.len() == self.doc.toc.len() && !self.doc.toc.is_empty() {
                    self.collapsed.clear();
                } else {
                    self.collapsed = (0..self.doc.toc.len()).collect();
                }
                self.invalidate_layout();
                return ViewerAction::Status("toggled all sections".to_string());
            }
            (KeyCode::Char(' '), KeyModifiers::NONE) => {
                return self.toggle_nearest_checkbox();
            }
            (KeyCode::Enter, KeyModifiers::NONE) => {
                return self.follow_focused_or_first_link();
            }
            (KeyCode::Char('f'), KeyModifiers::NONE) => {
                return self.open_nearest_footnote();
            }
            (KeyCode::Char('F'), _) => {
                if self.doc.frontmatter.is_some() {
                    self.frontmatter_collapsed = !self.frontmatter_collapsed;
                    self.invalidate_layout();
                    return ViewerAction::Status("toggled YAML frontmatter".to_string());
                }
                return ViewerAction::Status("no YAML frontmatter".to_string());
            }
            (KeyCode::Char('x'), KeyModifiers::NONE) => {
                return self.export_html();
            }
            (KeyCode::Char('X'), _) => {
                return self.export_pdf();
            }
            (KeyCode::Char('d'), KeyModifiers::NONE) => {
                return self.render_nearest_diagram();
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        if self.footnote_popup.is_some() {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.footnote_popup = None;
            }
            return ViewerAction::None;
        }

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
            MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Down(_) => {
                if in_toc {
                    let top_border = self.last_toc_area.y;
                    let bot_border = self
                        .last_toc_area
                        .y
                        .saturating_add(self.last_toc_area.height.saturating_sub(1));
                    if mouse.row > top_border && mouse.row < bot_border {
                        let clicked =
                            self.last_toc_scroll_start + (mouse.row - top_border - 1) as usize;
                        if clicked < self.doc.toc.len() {
                            self.toc_selected = clicked;
                            self.unfold_heading(clicked);
                            self.invalidate_layout();
                            if let Some(&target_line) = self.layout.heading_lines.get(clicked) {
                                self.scroll_y = target_line.min(self.max_scroll());
                            }
                        }
                    }
                } else if mouse.row >= self.last_doc_area.y
                    && mouse.row < self.last_doc_area.y + self.last_doc_area.height
                    && mouse.column >= self.last_doc_area.x
                    && mouse.column < self.last_doc_area.x + self.last_doc_area.width
                {
                    let line_idx = self.scroll_y + (mouse.row - self.last_doc_area.y) as usize;
                    let col = (mouse.column - self.last_doc_area.x) as usize;
                    if let Some(rl) = self.layout.lines.get(line_idx) {
                        if let Some(hit) = hit_test_line(&rl.hits, col) {
                            return self.handle_hit(hit.kind.clone());
                        }
                        if let Some(img_idx) = rl.image_idx {
                            self.inspecting_image = Some(img_idx);
                        }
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

        let show_toc_now = self.show_toc
            && !self.doc.toc.is_empty()
            && main_area.width >= 60
            && !self.preview_mode;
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
        let active_match = self
            .current_match
            .and_then(|i| self.matches.get(i))
            .copied();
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

        let diag_slots: Vec<_> = self.layout.diagram_slots.clone();
        for slot in diag_slots {
            let slot_end = slot.start_line + slot.target_size.height as usize;
            if slot_end <= self.scroll_y || slot.start_line >= self.scroll_y + vh {
                continue;
            }
            if let Some(proto) = self.diagrams.ensure_protocol(
                self.images.picker(),
                slot.diagram_idx,
                slot.target_size,
            ) {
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
                Span::styled(
                    count_info,
                    Style::default().fg(theme.muted).bg(theme.surface),
                ),
            ]);
            frame.render_widget(Paragraph::new(bar).style(theme.surface_style()), sa);
        }

        // Render image inspector modal if active
        if let Some(img_idx) = self.inspecting_image {
            self.render_image_modal(frame, area, img_idx, theme);
        }

        if let Some(label) = self.footnote_popup.clone() {
            self.render_footnote_modal(frame, area, &label, theme);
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
            let marker = if idx == self.toc_selected {
                "▸ "
            } else {
                "  "
            };
            let fold = if self.collapsed.contains(&idx) {
                "▸"
            } else {
                " "
            };
            let raw = format!("{marker}{fold}{indent}{}", item.text);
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
                    .fg(if item.level <= 2 {
                        theme.fg
                    } else {
                        theme.muted
                    })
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

    fn render_footnote_modal(&self, frame: &mut Frame, area: Rect, label: &str, theme: &Theme) {
        let popup_w = (area.width * 70 / 100).max(28).min(area.width);
        let popup_h = (area.height * 40 / 100).max(6).min(area.height);
        let x = area.x + (area.width.saturating_sub(popup_w)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_h)) / 2;
        let modal = Rect::new(x, y, popup_w, popup_h);
        frame.render_widget(Clear, modal);
        let body = self
            .doc
            .footnotes
            .iter()
            .find(|n| n.label == label)
            .map(|n| n.text.clone())
            .unwrap_or_else(|| "footnote not found".to_string());
        let block = Block::default()
            .title(format!(" Footnote [^{label}] "))
            .borders(Borders::ALL)
            .border_style(theme.active_border_style())
            .style(theme.base_style());
        let inner = block.inner(modal);
        frame.render_widget(block, modal);
        frame.render_widget(
            Paragraph::new(body)
                .style(theme.base_style())
                .wrap(Wrap { trim: false }),
            inner,
        );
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
                    format!(" Image {}/{}: {} ", img_idx + 1, self.doc.images.len(), alt),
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
                " [n/p] next/prev image  [I] load outside image  [Esc / i] close",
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
        if self.raw_mode {
            parts.push("RAW".to_string());
        }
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
            format!(
                " • {} img ({})",
                self.doc.images.len(),
                self.images.protocol_label()
            )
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
            ("I", "Load nearest image outside the document directory"),
            ("/, n / N", "Full-text search, next / prev match"),
            (
                "click / Enter",
                "Follow link under cursor / first visible link",
            ),
            ("Alt+← / Alt+→", "Markdown history back / forward"),
            ("r", "Toggle raw source / preview"),
            ("z / Z", "Fold current section / all sections"),
            ("Space / click ☐", "Toggle task checkbox and save"),
            ("f / click [^n]", "Open footnote popup"),
            ("F", "Toggle YAML frontmatter"),
            ("x / X", "Export HTML / PDF"),
            ("d / click diagram", "Render selected Mermaid/LaTeX block"),
            ("y / click [y] copy", "Copy nearest code or diagram source"),
        ]
    }
}

fn raw_layout(source: &str, viewport_width: usize, theme: &Theme) -> LayoutResult {
    let mut lines = Vec::new();
    for (i, line) in source.lines().enumerate() {
        let text = format!("{:>4} │ {}", i + 1, line);
        let clipped = truncate_display(&text, viewport_width.max(8));
        lines.push(layout::RenderedLine {
            line: Line::from(Span::styled(clipped.clone(), theme.base_style())),
            plain: line.to_string(),
            image_idx: None,
            link_url: None,
            hits: Vec::new(),
        });
    }
    if lines.is_empty() {
        lines.push(layout::RenderedLine {
            line: Line::default(),
            plain: String::new(),
            image_idx: None,
            link_url: None,
            hits: Vec::new(),
        });
    }
    LayoutResult {
        lines,
        heading_lines: Vec::new(),
        image_slots: Vec::new(),
        diagram_slots: Vec::new(),
        code_block_ranges: Vec::new(),
        diagram_ranges: Vec::new(),
    }
}
