pub mod model;
pub mod path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::data::transform::SourceFormat;
use crate::data::viewers::TransformPanel;
use crate::format::Format;
use crate::theme::Theme;
use crate::viewers::ViewerAction;
use crate::viewers::text::{TextViewer, slice_by_display_col};

use self::model::{NodeKey, NodeValue, TreeData};
use self::path::{format_jsonpath, format_subtree_for_copy};

#[derive(Debug, Clone)]
pub struct VisibleRow {
    pub node_id: usize,
    pub guide_prefix: String,
}

pub struct TreeViewer {
    format: Format,
    tree: Option<TreeData>,
    parse_error: Option<String>,
    expanded: Vec<bool>,
    visible: Vec<VisibleRow>,
    pub selected: usize,
    pub scroll_y: usize,
    pub scroll_x: usize,
    last_tree_area: Rect,
    // Raw toggle
    pub raw_mode: bool,
    raw_viewer: TextViewer,
    // Deep search
    pub search_mode: bool,
    pub search_query: String,
    search_matches: Vec<usize>, // node_ids across entire tree
    current_match: Option<usize>,
    source: String,
    transform: Option<TransformPanel>,
}

impl TreeViewer {
    pub fn new(content: &str, format: Format) -> Self {
        let raw_viewer = TextViewer::new(content, format.syntax_extension());
        let mut viewer = Self {
            format,
            tree: None,
            parse_error: None,
            expanded: Vec::new(),
            visible: Vec::new(),
            selected: 0,
            scroll_y: 0,
            scroll_x: 0,
            last_tree_area: Rect::default(),
            raw_mode: false,
            raw_viewer,
            search_mode: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            current_match: None,
            source: content.to_string(),
            transform: None,
        };
        viewer.load_tree(content, true, None);
        viewer
    }

    pub fn reload(&mut self, content: &str) {
        self.source = content.to_string();
        self.transform = None;
        self.raw_viewer.reload(content);
        let prev_path = self.selected_jsonpath();
        let had_parse_error = self.parse_error.is_some();
        let prev_expanded: Option<std::collections::HashSet<String>> =
            self.tree.as_ref().map(|t| {
                t.nodes
                    .iter()
                    .filter(|n| self.expanded.get(n.id).copied().unwrap_or(false))
                    .map(|n| format_jsonpath(t, n.id))
                    .collect()
            });

        self.load_tree(content, false, prev_expanded.as_ref());
        if had_parse_error && self.tree.is_some() {
            self.raw_mode = false;
        }
        if let Some(target_path) = prev_path
            && let Some(pos) = self.visible.iter().position(|r| {
                self.tree
                    .as_ref()
                    .is_some_and(|t| format_jsonpath(t, r.node_id) == target_path)
            })
        {
            self.selected = pos;
        }
        if !self.search_query.is_empty() {
            self.recompute_search(false);
        }
    }

    fn load_tree(
        &mut self,
        content: &str,
        reset_fold: bool,
        preserved_expanded: Option<&std::collections::HashSet<String>>,
    ) {
        match TreeData::parse(content, self.format) {
            Ok(tree) => {
                let n = tree.len();
                let mut expanded = vec![false; n];
                for node in &tree.nodes {
                    if node.value.is_container() {
                        if let Some(prev) = preserved_expanded {
                            let jp = format_jsonpath(&tree, node.id);
                            expanded[node.id] = prev.contains(&jp);
                        } else {
                            expanded[node.id] = node.depth <= 2;
                        }
                    }
                }
                self.tree = Some(tree);
                self.parse_error = None;
                self.expanded = expanded;
                if reset_fold {
                    self.selected = 0;
                    self.scroll_y = 0;
                }
                self.rebuild_visible();
                let max_sel = self.visible.len().saturating_sub(1);
                self.selected = self.selected.min(max_sel);
                self.scroll_y = self.scroll_y.min(max_sel);
            }
            Err(err) => {
                self.tree = None;
                self.parse_error = Some(err.to_string());
                self.expanded.clear();
                self.visible.clear();
                self.raw_mode = true;
            }
        }
    }

    pub fn is_capturing_input(&self) -> bool {
        if self.transform.is_some() {
            true
        } else if self.raw_mode {
            self.raw_viewer.is_capturing_input()
        } else {
            self.search_mode
        }
    }

    pub fn tree_data(&self) -> Option<&TreeData> {
        self.tree.as_ref()
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    pub fn current_line(&self) -> usize {
        if self.raw_mode {
            self.raw_viewer.cursor_line + 1
        } else {
            self.selected + 1
        }
    }

    pub fn selected_node_id(&self) -> Option<usize> {
        self.visible.get(self.selected).map(|r| r.node_id)
    }

    pub fn selected_jsonpath(&self) -> Option<String> {
        let tree = self.tree.as_ref()?;
        let id = self.selected_node_id()?;
        Some(format_jsonpath(tree, id))
    }

    pub fn fold_to_depth(&mut self, max_depth: usize) {
        let Some(tree) = &self.tree else { return };
        for node in &tree.nodes {
            if node.value.is_container() {
                self.expanded[node.id] = node.depth < max_depth;
            }
        }
        let prev_id = self.selected_node_id();
        self.rebuild_visible();
        if let Some(pid) = prev_id {
            self.select_node_or_ancestor(pid);
        }
    }

    pub fn expand_all(&mut self) {
        let Some(tree) = &self.tree else { return };
        for node in &tree.nodes {
            if node.value.is_container() {
                self.expanded[node.id] = true;
            }
        }
        let prev_id = self.selected_node_id();
        self.rebuild_visible();
        if let Some(pid) = prev_id {
            self.select_node_or_ancestor(pid);
        }
    }

    pub fn collapse_all(&mut self) {
        let Some(tree) = &self.tree else { return };
        for node in &tree.nodes {
            if node.value.is_container() {
                // Keep root expanded so top-level keys/items stay visible
                self.expanded[node.id] = node.depth == 0;
            }
        }
        let prev_id = self.selected_node_id();
        self.rebuild_visible();
        if let Some(pid) = prev_id {
            self.select_node_or_ancestor(pid);
        }
    }

    pub fn search_deep(&mut self, query: &str) -> usize {
        self.search_query = query.to_string();
        self.recompute_search(true);
        self.search_matches.len()
    }

    fn rebuild_visible(&mut self) {
        self.visible.clear();
        let Some(tree) = &self.tree else { return };
        let mut ancestor_has_next = Vec::new();
        dfs_visible(
            tree,
            &self.expanded,
            &mut self.visible,
            tree.root,
            true,
            &mut ancestor_has_next,
        );
    }

    fn expand_ancestors_and_select(&mut self, target_id: usize) {
        let Some(tree) = &self.tree else { return };
        let mut cur = tree.node(target_id).parent;
        while let Some(pid) = cur {
            if pid < self.expanded.len() {
                self.expanded[pid] = true;
            }
            cur = tree.node(pid).parent;
        }
        self.rebuild_visible();
        if let Some(pos) = self.visible.iter().position(|r| r.node_id == target_id) {
            self.selected = pos;
            self.ensure_selected_visible();
        }
    }

    fn select_node_or_ancestor(&mut self, mut node_id: usize) {
        let Some(tree) = &self.tree else { return };
        loop {
            if let Some(pos) = self.visible.iter().position(|r| r.node_id == node_id) {
                self.selected = pos;
                self.ensure_selected_visible();
                return;
            }
            if let Some(parent) = tree.node(node_id).parent {
                node_id = parent;
            } else {
                self.selected = 0;
                self.scroll_y = 0;
                return;
            }
        }
    }

    fn recompute_search(&mut self, jump: bool) {
        self.search_matches.clear();
        self.current_match = None;
        if self.search_query.is_empty() {
            return;
        }
        let Some(tree) = &self.tree else { return };
        let needle = self.search_query.to_lowercase();

        for node in &tree.nodes {
            let key_hit = match &node.key {
                Some(NodeKey::Field(k)) => k.to_lowercase().contains(&needle),
                Some(NodeKey::Index(i)) => format!("[{i}]").contains(&needle),
                None => false,
            };
            let val_hit = node
                .value
                .scalar_search_text()
                .is_some_and(|v| v.to_lowercase().contains(&needle));
            if key_hit || val_hit {
                self.search_matches.push(node.id);
            }
        }

        if !self.search_matches.is_empty() {
            let cur_id = self.selected_node_id().unwrap_or(0);
            let next = self
                .search_matches
                .iter()
                .position(|&id| id >= cur_id)
                .unwrap_or(0);
            self.current_match = Some(next);
            if jump {
                let target = self.search_matches[next];
                self.expand_ancestors_and_select(target);
            }
        }
    }

    fn ensure_selected_visible(&mut self) {
        let vh = (self.last_tree_area.height as usize).max(1);
        if self.selected < self.scroll_y {
            self.scroll_y = self.selected;
        } else if self.selected >= self.scroll_y + vh {
            self.scroll_y = self.selected + 1 - vh;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, theme: &Theme) -> ViewerAction {
        if let Some(panel) = self.transform.as_mut() {
            let action = panel.handle_key(key);
            if TransformPanel::wants_close(&action) {
                self.transform = None;
                return ViewerAction::None;
            }
            return action;
        }

        // Raw/Tree toggle works unless actively typing in a search box
        if !self.is_capturing_input()
            && key.code == KeyCode::Char('r')
            && key.modifiers == KeyModifiers::NONE
        {
            if self.tree.is_none() {
                return ViewerAction::Status(
                    self.parse_error
                        .clone()
                        .unwrap_or_else(|| "Tree view unavailable (parse error)".to_string()),
                );
            }
            self.raw_mode = !self.raw_mode;
            return ViewerAction::Status(if self.raw_mode {
                "View: Raw syntax-highlighted source".to_string()
            } else {
                "View: Interactive Tree".to_string()
            });
        }

        if self.raw_mode {
            return self.raw_viewer.handle_key(key, theme);
        }

        if self.search_mode {
            match key.code {
                KeyCode::Esc => {
                    self.search_mode = false;
                }
                KeyCode::Enter => {
                    self.search_mode = false;
                    self.recompute_search(true);
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.recompute_search(true);
                }
                KeyCode::Char(c) => {
                    self.search_query.push(c);
                    self.recompute_search(true);
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        let max_sel = self.visible.len().saturating_sub(1);
        let half = ((self.last_tree_area.height as usize) / 2).max(1);

        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.selected = (self.selected + 1).min(max_sel);
                self.ensure_selected_visible();
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.selected = self.selected.saturating_sub(1);
                self.ensure_selected_visible();
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) | (KeyCode::PageDown, _) => {
                let max_scroll = self
                    .visible
                    .len()
                    .saturating_sub((self.last_tree_area.height as usize).max(1));
                self.selected = (self.selected + half).min(max_sel);
                self.scroll_y = (self.scroll_y + half).min(max_scroll);
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) | (KeyCode::PageUp, _) => {
                self.selected = self.selected.saturating_sub(half);
                self.scroll_y = self.scroll_y.saturating_sub(half);
            }
            (KeyCode::Char('g') | KeyCode::Home, KeyModifiers::NONE) => {
                self.selected = 0;
                self.scroll_y = 0;
            }
            (KeyCode::Char('G') | KeyCode::End, _) => {
                self.selected = max_sel;
                self.scroll_y =
                    max_sel.saturating_sub((self.last_tree_area.height as usize).saturating_sub(1));
            }
            (KeyCode::Enter | KeyCode::Char(' '), _) => {
                if let Some(id) = self.selected_node_id()
                    && let Some(tree) = &self.tree
                    && tree.node(id).value.is_container()
                {
                    self.expanded[id] = !self.expanded[id];
                    self.rebuild_visible();
                }
            }
            (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE) => {
                if let Some(id) = self.selected_node_id()
                    && let Some(tree) = &self.tree
                {
                    let node = tree.node(id);
                    if node.value.is_container() {
                        if !self.expanded[id] {
                            self.expanded[id] = true;
                            self.rebuild_visible();
                        } else if !node.value.children().is_empty() {
                            self.selected =
                                (self.selected + 1).min(self.visible.len().saturating_sub(1));
                            self.ensure_selected_visible();
                        }
                    } else {
                        self.scroll_x = self.scroll_x.saturating_add(4);
                    }
                }
            }
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                if self.scroll_x > 0 {
                    self.scroll_x = self.scroll_x.saturating_sub(4);
                } else if let Some(id) = self.selected_node_id()
                    && let Some(tree) = &self.tree
                {
                    let node = tree.node(id);
                    if node.value.is_container() && self.expanded[id] {
                        self.expanded[id] = false;
                        self.rebuild_visible();
                    } else if let Some(parent_id) = node.parent {
                        self.select_node_or_ancestor(parent_id);
                    }
                }
            }
            (KeyCode::Char('0'), KeyModifiers::NONE) => {
                self.scroll_x = 0;
            }
            (KeyCode::Char('E'), _) => {
                self.expand_all();
            }
            (KeyCode::Char('C'), _) => {
                self.collapse_all();
            }
            (KeyCode::Char(c @ '1'..='9'), KeyModifiers::NONE) => {
                let depth = (c as u8 - b'0') as usize;
                self.fold_to_depth(depth);
                return ViewerAction::Status(format!("Folded to depth {depth}"));
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                if let Some(jp) = self.selected_jsonpath() {
                    return ViewerAction::Copy {
                        label: "JSONPath".to_string(),
                        text: jp,
                    };
                }
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(tree) = &self.tree
                    && let Some(id) = self.selected_node_id()
                {
                    let pretty = format_subtree_for_copy(tree, id);
                    let jp = format_jsonpath(tree, id);
                    return ViewerAction::Copy {
                        label: format!("value at {jp}"),
                        text: pretty,
                    };
                }
            }
            (KeyCode::Char('t'), KeyModifiers::NONE) => {
                if let Some(src) = SourceFormat::from_peek(self.format, false) {
                    self.transform = Some(TransformPanel::open(
                        self.source.clone(),
                        src,
                        format!("document.{}", self.format.syntax_extension()),
                        std::env::current_dir().ok(),
                    ));
                }
            }
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                self.search_mode = true;
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                if !self.search_matches.is_empty() {
                    let next = self
                        .current_match
                        .map(|i| (i + 1) % self.search_matches.len())
                        .unwrap_or(0);
                    self.current_match = Some(next);
                    let target = self.search_matches[next];
                    self.expand_ancestors_and_select(target);
                }
            }
            (KeyCode::Char('N'), _) => {
                if !self.search_matches.is_empty() {
                    let prev = self
                        .current_match
                        .map(|i| (i + self.search_matches.len() - 1) % self.search_matches.len())
                        .unwrap_or(0);
                    self.current_match = Some(prev);
                    let target = self.search_matches[prev];
                    self.expand_ancestors_and_select(target);
                }
            }
            (KeyCode::Esc, _) => {
                self.search_query.clear();
                self.search_matches.clear();
                self.current_match = None;
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        if self.raw_mode {
            return self.raw_viewer.handle_mouse(mouse, area);
        }

        let max_sel = self.visible.len().saturating_sub(1);
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                let max_scroll = self
                    .visible
                    .len()
                    .saturating_sub((self.last_tree_area.height as usize).max(1));
                self.scroll_y = (self.scroll_y + 3).min(max_scroll);
                if self.selected < self.scroll_y {
                    self.selected = self.scroll_y;
                }
            }
            MouseEventKind::ScrollUp => {
                self.scroll_y = self.scroll_y.saturating_sub(3);
                let bottom = (self.scroll_y
                    + (self.last_tree_area.height as usize).saturating_sub(1))
                .min(max_sel);
                if self.selected > bottom {
                    self.selected = bottom;
                }
            }
            MouseEventKind::Down(_) => {
                let ta = self.last_tree_area;
                if mouse.row >= ta.y && mouse.row < ta.y + ta.height {
                    let clicked = self.scroll_y + (mouse.row - ta.y) as usize;
                    if clicked <= max_sel {
                        if self.selected == clicked
                            && let Some(row) = self.visible.get(clicked)
                            && let Some(tree) = &self.tree
                            && tree.node(row.node_id).value.is_container()
                        {
                            let id = row.node_id;
                            self.expanded[id] = !self.expanded[id];
                            self.rebuild_visible();
                        } else {
                            self.selected = clicked;
                        }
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

        if self.raw_mode {
            self.raw_viewer.render(frame, area, theme);
            if let Some(panel) = &self.transform {
                panel.render(frame, area, theme);
            }
            return;
        }

        let constraints = if self.search_mode {
            vec![
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
            ]
        } else {
            vec![Constraint::Length(1), Constraint::Min(1)]
        };

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);

        let path_area = chunks[0];
        let tree_area = chunks[1];
        let search_area = chunks.get(2).copied();
        self.last_tree_area = tree_area;

        // 1. Live JSONPath bar
        let jp = self.selected_jsonpath().unwrap_or_else(|| "$".to_string());
        let path_line = Line::from(vec![
            Span::styled(
                " PATH ",
                Style::default()
                    .fg(theme.selection_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {jp}"),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.surface)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "   [p] copy path  [y] copy value  [r] raw",
                Style::default().fg(theme.muted).bg(theme.surface),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(path_line).style(theme.surface_style()),
            path_area,
        );

        // 2. Tree viewport
        let Some(tree) = &self.tree else {
            let msg = self
                .parse_error
                .as_deref()
                .unwrap_or("Unable to parse structured document");
            frame.render_widget(
                Paragraph::new(msg).style(Style::default().fg(theme.error).bg(theme.bg)),
                tree_area,
            );
            return;
        };

        let vh = tree_area.height as usize;
        let end = (self.scroll_y + vh).min(self.visible.len());
        let active_match_id = self
            .current_match
            .and_then(|i| self.search_matches.get(i))
            .copied();

        let mut lines = Vec::with_capacity(vh);
        for vis_idx in self.scroll_y..end {
            let row = &self.visible[vis_idx];
            let node = tree.node(row.node_id);
            let is_selected = vis_idx == self.selected;
            let is_active_hit = active_match_id == Some(node.id);
            let is_hit = !self.search_query.is_empty()
                && self.search_matches.binary_search(&node.id).is_ok();

            let row_bg = if is_selected {
                theme.selection_bg
            } else {
                theme.bg
            };

            let mut spans: Vec<Span> = Vec::new();
            spans.push(Span::styled(
                if is_selected { "▸ " } else { "  " },
                Style::default()
                    .fg(if is_selected {
                        theme.accent
                    } else {
                        theme.muted
                    })
                    .bg(row_bg),
            ));

            if !row.guide_prefix.is_empty() {
                spans.push(Span::styled(
                    row.guide_prefix.clone(),
                    Style::default().fg(theme.tree_guide).bg(row_bg),
                ));
            }

            // Fold chevron for containers
            if node.value.is_container() {
                let open = self.expanded.get(node.id).copied().unwrap_or(false);
                spans.push(Span::styled(
                    if open { "▾ " } else { "▸ " },
                    Style::default()
                        .fg(theme.accent)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ));
            }

            // Key / index badge
            let match_bg = if is_active_hit {
                Some((theme.search_active_fg, theme.search_active_bg))
            } else if is_hit {
                Some((theme.search_fg, theme.search_bg))
            } else {
                None
            };

            match &node.key {
                Some(NodeKey::Field(k)) => {
                    let st = if let Some((fg, bg)) = match_bg
                        && k.to_lowercase().contains(&self.search_query.to_lowercase())
                    {
                        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .fg(if is_selected {
                                theme.selection_fg
                            } else {
                                theme.key
                            })
                            .bg(row_bg)
                            .add_modifier(Modifier::BOLD)
                    };
                    spans.push(Span::styled(k.clone(), st));
                    spans.push(Span::styled(
                        ": ",
                        Style::default().fg(theme.muted).bg(row_bg),
                    ));
                }
                Some(NodeKey::Index(i)) => {
                    spans.push(Span::styled(
                        format!("[{i}] "),
                        Style::default().fg(theme.accent_secondary).bg(row_bg),
                    ));
                }
                None => {
                    let root_lbl = match &node.value {
                        NodeValue::Object(_) => "root ",
                        NodeValue::Array(_) => "root ",
                        _ => "",
                    };
                    if !root_lbl.is_empty() {
                        spans.push(Span::styled(
                            root_lbl,
                            Style::default()
                                .fg(theme.muted)
                                .bg(row_bg)
                                .add_modifier(Modifier::BOLD),
                        ));
                    }
                }
            }

            // Value rendering with type colors
            match &node.value {
                NodeValue::Object(_) | NodeValue::Array(_) => {
                    let open = self.expanded.get(node.id).copied().unwrap_or(false);
                    let summary = node.value.collapsed_summary();
                    let text = if open {
                        summary
                    } else {
                        format!("{summary} …")
                    };
                    spans.push(Span::styled(
                        text,
                        Style::default()
                            .fg(theme.muted)
                            .bg(row_bg)
                            .add_modifier(if open {
                                Modifier::empty()
                            } else {
                                Modifier::ITALIC
                            }),
                    ));
                }
                NodeValue::String(s) => {
                    let display = format!("\"{}\"", s.replace('\n', "\\n"));
                    let st = if let Some((fg, bg)) = match_bg
                        && s.to_lowercase().contains(&self.search_query.to_lowercase())
                    {
                        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.string).bg(row_bg)
                    };
                    spans.push(Span::styled(display, st));
                }
                NodeValue::Number(n) => {
                    let st = if let Some((fg, bg)) = match_bg
                        && n.to_lowercase().contains(&self.search_query.to_lowercase())
                    {
                        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.number).bg(row_bg)
                    };
                    spans.push(Span::styled(n.clone(), st));
                }
                NodeValue::Bool(b) => {
                    spans.push(Span::styled(
                        b.to_string(),
                        Style::default()
                            .fg(theme.boolean)
                            .bg(row_bg)
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                NodeValue::Null => {
                    spans.push(Span::styled(
                        "null",
                        Style::default()
                            .fg(theme.null)
                            .bg(row_bg)
                            .add_modifier(Modifier::ITALIC),
                    ));
                }
            }

            if self.scroll_x > 0 {
                // Apply horizontal scroll across concatenated spans cleanly
                let mut rem = self.scroll_x;
                let mut shifted = Vec::new();
                for sp in spans {
                    let txt = sp.content.as_ref();
                    let w = unicode_width::UnicodeWidthStr::width(txt);
                    if rem >= w {
                        rem -= w;
                    } else if rem > 0 {
                        let cut = slice_by_display_col(txt, rem).to_string();
                        rem = 0;
                        shifted.push(Span::styled(cut, sp.style));
                    } else {
                        shifted.push(sp);
                    }
                }
                lines.push(Line::from(shifted).style(Style::default().bg(row_bg)));
            } else {
                lines.push(Line::from(spans).style(Style::default().bg(row_bg)));
            }
        }

        frame.render_widget(Paragraph::new(lines).style(theme.base_style()), tree_area);

        // 3. Search bar
        if let Some(sa) = search_area {
            let count_info = if self.search_query.is_empty() {
                String::new()
            } else if self.search_matches.is_empty() {
                " [no matches]".to_string()
            } else {
                format!(
                    " [{}/{}]",
                    self.current_match.map(|i| i + 1).unwrap_or(0),
                    self.search_matches.len()
                )
            };
            let bar = Line::from(vec![
                Span::styled(
                    " Deep Search /",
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

        if let Some(panel) = &self.transform {
            panel.render(frame, area, theme);
        }
    }

    pub fn status_left(&self) -> String {
        if self.raw_mode {
            return format!("RAW • {}", self.raw_viewer.status_left());
        }
        let total = self.tree.as_ref().map(TreeData::len).unwrap_or(0);
        let mut s = format!("{} visible / {total} nodes", self.visible.len());
        if !self.search_query.is_empty() {
            s.push_str(&format!(
                " • /{}/ ({}/{})",
                self.search_query,
                self.current_match.map(|i| i + 1).unwrap_or(0),
                self.search_matches.len()
            ));
        }
        s
    }

    pub fn status_right(&self) -> String {
        if self.raw_mode {
            return self.raw_viewer.status_right();
        }
        let total = self.visible.len().max(1);
        let pct = ((self.selected + 1) * 100) / total;
        format!("{pct}% • {}/{total}", self.selected + 1)
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k, ↑ / ↓", "Move selection down / up"),
            ("Enter / Space", "Toggle fold on selected object/array"),
            (
                "l / h, → / ←",
                "Expand or step in / collapse or go to parent",
            ),
            ("E / C", "Expand all / collapse all"),
            ("1 .. 9", "Fold tree to depth level 1..9"),
            ("p / y", "Copy JSONPath / pretty-printed value or subtree"),
            (
                "/, n / N",
                "Deep search keys & values (auto-expands branches)",
            ),
            ("r", "Toggle Tree view / Raw syntax-highlighted source"),
            (
                "t",
                "Transform JSON/YAML/TOML/CSV with preview, copy, save-as",
            ),
        ]
    }
}

fn dfs_visible(
    tree: &TreeData,
    expanded: &[bool],
    visible: &mut Vec<VisibleRow>,
    node_id: usize,
    is_last: bool,
    ancestor_has_next: &mut Vec<bool>,
) {
    let mut prefix = String::new();
    if !ancestor_has_next.is_empty() {
        for &has_next in &ancestor_has_next[..ancestor_has_next.len() - 1] {
            if has_next {
                prefix.push_str("│ ");
            } else {
                prefix.push_str("  ");
            }
        }
        if is_last {
            prefix.push_str("└─");
        } else {
            prefix.push_str("├─");
        }
    }

    visible.push(VisibleRow {
        node_id,
        guide_prefix: prefix,
    });

    let node = tree.node(node_id);
    if node.value.is_container() && expanded.get(node_id).copied().unwrap_or(false) {
        let children = node.value.children();
        let count = children.len();
        for (idx, &cid) in children.iter().enumerate() {
            let child_last = idx + 1 == count;
            ancestor_has_next.push(!child_last);
            dfs_visible(tree, expanded, visible, cid, child_last, ancestor_has_next);
            ancestor_has_next.pop();
        }
    }
}
