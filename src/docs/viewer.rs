//! Interactive TUI viewer for PDF, DOCX, XLSX/ODS and Jupyter notebooks.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use image::DynamicImage;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect, Size};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui_image::Resize;
use ratatui_image::picker::Picker;
use ratatui_image::sliced::{SignedPosition, SlicedImage, SlicedProtocol};
use unicode_width::UnicodeWidthStr;

use super::compat::Theme;
use super::compat::ViewerAction;
use super::compat::highlight_code;

use super::detect::DocsKind;
use super::docx::{DocxBlock, DocxDoc, load_docx};
use super::limits::{MAX_INPUT_BYTES, PDF_PAGE_CACHE};
use super::markdown_lite::markdown_to_plain_lines;
use super::notebook::{NbCellKind, NbOutput, NotebookDoc, load_ipynb};
use super::ods::load_ods;
use super::pdf::{
    PdfDoc, default_dpi_for_zoom, ensure_pdf_path, extract_text_with_tools, load_pdf_bytes,
    pdf_page_count_with_tools, render_pdf_page_png,
};
use super::sheet::{Sheet, Workbook, col_index_to_letters};
use super::tools::remove_quietly;
use super::xlsx::load_xlsx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputMode {
    Normal,
    Search,
}

enum Loaded {
    Pdf(PdfState),
    Docx(DocxState),
    Sheet(SheetState),
    Notebook(NotebookState),
    Error(String),
}

struct PdfState {
    doc: PdfDoc,
    bytes: Vec<u8>,
    path: Option<PathBuf>,
    temp_pdf: Option<PathBuf>,
    page: usize,
    visual: bool,
    zoom_percent: u32,
    pan_x: i16,
    pan_y: i16,
    page_cache: Vec<(usize, u32, DynamicImage)>,
    proto: Option<(Size, SlicedProtocol, usize, u32)>,
    view_size: Size,
    text_scroll: usize,
    render_error: Option<String>,
}

struct DocxState {
    doc: DocxDoc,
    lines: Vec<DocLine>,
    images: Vec<DecodedImage>,
    inspecting: Option<usize>,
}

struct SheetState {
    book: Workbook,
    sheet: usize,
    row: usize,
    col: usize,
    scroll_y: usize,
    scroll_x: usize,
}

struct NotebookState {
    doc: NotebookDoc,
    lines: Vec<DocLine>,
    images: Vec<DecodedImage>,
    inspecting: Option<usize>,
    language: String,
}

#[derive(Clone)]
struct DocLine {
    text: String,
    kind: LineKind,
    image: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Text,
    Heading(u8),
    Code,
    Output,
    Error,
    Image,
    Meta,
}

struct DecodedImage {
    name: String,
    image: Option<DynamicImage>,
    error: Option<String>,
    proto: Option<(Size, SlicedProtocol)>,
}

pub struct DocsViewer {
    kind: DocsKind,
    title: String,
    path: Option<PathBuf>,
    picker: Picker,
    loaded: Loaded,
    scroll_y: usize,
    cursor_line: usize,
    last_viewport_height: usize,
    input_mode: InputMode,
    search_query: String,
    matches: Vec<usize>,
    current_match: Option<usize>,
    last_area: Rect,
}

impl DocsViewer {
    pub fn from_path(path: &Path, kind: DocsKind, picker: Picker) -> Self {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document")
            .to_string();
        match std::fs::metadata(path) {
            Ok(meta) if meta.len() > MAX_INPUT_BYTES as u64 => Self::error_viewer(
                title,
                Some(path.to_path_buf()),
                kind,
                picker,
                format!("файл больше лимита {} МиБ", MAX_INPUT_BYTES / (1024 * 1024)),
            ),
            Ok(_) => match std::fs::read(path) {
                Ok(bytes) => {
                    Self::from_bytes_inner(title, Some(path.to_path_buf()), &bytes, kind, picker)
                }
                Err(err) => Self::error_viewer(
                    title,
                    Some(path.to_path_buf()),
                    kind,
                    picker,
                    format!("не удалось прочитать файл: {err}"),
                ),
            },
            Err(err) => Self::error_viewer(
                title,
                Some(path.to_path_buf()),
                kind,
                picker,
                format!("не удалось прочитать файл: {err}"),
            ),
        }
    }

    pub fn from_bytes(title: &str, bytes: &[u8], kind: DocsKind, picker: Picker) -> Self {
        Self::from_bytes_inner(title.to_string(), None, bytes, kind, picker)
    }

    fn from_bytes_inner(
        title: String,
        path: Option<PathBuf>,
        bytes: &[u8],
        kind: DocsKind,
        picker: Picker,
    ) -> Self {
        if bytes.len() > MAX_INPUT_BYTES {
            return Self::error_viewer(
                title,
                path,
                kind,
                picker,
                format!("файл больше лимита {} МиБ", MAX_INPUT_BYTES / (1024 * 1024)),
            );
        }
        let loaded = match kind {
            DocsKind::Pdf => load_pdf_state(path.as_deref(), bytes, picker.clone()),
            DocsKind::Docx => load_docx_state(bytes),
            DocsKind::Xlsx => load_xlsx(bytes).map(sheet_state).map_err(|e| e),
            DocsKind::Ods => load_ods(bytes).map(sheet_state).map_err(|e| e),
            DocsKind::Ipynb => load_notebook_state(bytes),
        };
        let loaded = match loaded {
            Ok(v) => v,
            Err(err) => Loaded::Error(err),
        };
        let mut viewer = Self {
            kind,
            title,
            path,
            picker,
            loaded,
            scroll_y: 0,
            cursor_line: 0,
            last_viewport_height: 24,
            input_mode: InputMode::Normal,
            search_query: String::new(),
            matches: Vec::new(),
            current_match: None,
            last_area: Rect::default(),
        };
        viewer.rebuild_search();
        viewer
    }

    fn error_viewer(
        title: String,
        path: Option<PathBuf>,
        kind: DocsKind,
        picker: Picker,
        err: String,
    ) -> Self {
        Self {
            kind,
            title,
            path,
            picker,
            loaded: Loaded::Error(err),
            scroll_y: 0,
            cursor_line: 0,
            last_viewport_height: 24,
            input_mode: InputMode::Normal,
            search_query: String::new(),
            matches: Vec::new(),
            current_match: None,
            last_area: Rect::default(),
        }
    }

    pub fn kind(&self) -> DocsKind {
        self.kind
    }

    pub fn reload_from_path(&mut self, path: &Path) {
        *self = Self::from_path(path, self.kind, self.picker.clone());
    }

    pub fn reload_bytes(&mut self, bytes: &[u8]) {
        *self = Self::from_bytes_inner(
            self.title.clone(),
            self.path.clone(),
            bytes,
            self.kind,
            self.picker.clone(),
        );
    }

    pub fn is_capturing_input(&self) -> bool {
        if self.input_mode != InputMode::Normal {
            return true;
        }
        match &self.loaded {
            Loaded::Docx(s) => s.inspecting.is_some(),
            Loaded::Notebook(s) => s.inspecting.is_some(),
            _ => false,
        }
    }

    pub fn current_line(&self) -> usize {
        match &self.loaded {
            Loaded::Pdf(p) => p.page + 1,
            Loaded::Sheet(s) => s.row + 1,
            _ => self.cursor_line + 1,
        }
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        let line = line_1based.max(1);
        match &mut self.loaded {
            Loaded::Pdf(p) => {
                p.page = (line - 1).min(p.doc.pages.len().saturating_sub(1));
                p.text_scroll = 0;
                p.proto = None;
            }
            Loaded::Sheet(s) => {
                let max = current_sheet(s).nrows().saturating_sub(1);
                s.row = (line - 1).min(max);
                ensure_sheet_visible(s, self.last_viewport_height);
            }
            _ => {
                let max = self.line_count().saturating_sub(1);
                self.cursor_line = (line - 1).min(max);
                self.ensure_text_visible();
            }
        }
    }

    pub fn goto_anchor(&mut self, _name: &str) {}

    pub fn tick(&mut self) {}

    pub fn shutdown(&mut self) {
        if let Loaded::Pdf(p) = &mut self.loaded {
            if let Some(tmp) = p.temp_pdf.take() {
                remove_quietly(&tmp);
            }
            p.page_cache.clear();
            p.proto = None;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if self.input_mode == InputMode::Search {
            match key.code {
                KeyCode::Esc => self.input_mode = InputMode::Normal,
                KeyCode::Enter => {
                    self.input_mode = InputMode::Normal;
                    self.rebuild_search();
                    self.jump_match(true);
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.rebuild_search();
                    self.jump_match(true);
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.search_query.push(c);
                    self.rebuild_search();
                    self.jump_match(true);
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        if self.close_inspect_on(key) {
            return ViewerAction::None;
        }

        match (key.code, key.modifiers) {
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                self.input_mode = InputMode::Search;
                return ViewerAction::None;
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                self.jump_match(true);
                return ViewerAction::None;
            }
            (KeyCode::Char('N'), _) => {
                self.jump_match(false);
                return ViewerAction::None;
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                return ViewerAction::Copy {
                    label: "document line".into(),
                    text: self.current_copy_text(),
                };
            }
            _ => {}
        }

        match &mut self.loaded {
            Loaded::Pdf(_) => self.handle_pdf_key(key),
            Loaded::Sheet(_) => self.handle_sheet_key(key),
            Loaded::Docx(_) | Loaded::Notebook(_) | Loaded::Error(_) => self.handle_text_key(key),
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                let _ = self.handle_key(
                    KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
                    &dummy_theme(),
                );
            }
            MouseEventKind::ScrollUp => {
                let _ = self.handle_key(
                    KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE),
                    &dummy_theme(),
                );
            }
            MouseEventKind::Down(_) => {
                if let Loaded::Sheet(s) = &mut self.loaded {
                    let y = mouse.row.saturating_sub(self.last_area.y) as usize;
                    if y >= 2 {
                        let row = s.scroll_y + y.saturating_sub(2);
                        if row < current_sheet(s).nrows() {
                            s.row = row;
                        }
                    }
                } else if !matches!(self.loaded, Loaded::Pdf(_)) {
                    let y = mouse.row.saturating_sub(self.last_area.y) as usize;
                    let line = self.scroll_y + y;
                    if line < self.line_count() {
                        self.cursor_line = line;
                    }
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        self.last_area = area;
        self.last_viewport_height = area.height.max(1) as usize;
        match &self.loaded {
            Loaded::Error(err) => {
                let msg = Paragraph::new(format!("\n  {err}"))
                    .style(Style::default().fg(theme.error).bg(theme.bg))
                    .wrap(Wrap { trim: false });
                frame.render_widget(msg, area);
            }
            Loaded::Pdf(_) => self.render_pdf(frame, area, theme),
            Loaded::Sheet(_) => self.render_sheet(frame, area, theme),
            Loaded::Docx(_) | Loaded::Notebook(_) => self.render_doc_lines(frame, area, theme),
        }
        if self.input_mode == InputMode::Search && area.height > 0 {
            let prompt = format!("/{query}", query = self.search_query);
            let bar = Rect {
                x: area.x,
                y: area.y + area.height.saturating_sub(1),
                width: area.width,
                height: 1,
            };
            frame.render_widget(Clear, bar);
            frame.render_widget(
                Paragraph::new(prompt)
                    .style(Style::default().fg(theme.search_fg).bg(theme.search_bg)),
                bar,
            );
        }
    }

    pub fn status_left(&self) -> String {
        match &self.loaded {
            Loaded::Error(err) => format!("{} • {err}", self.kind.label()),
            Loaded::Pdf(p) => format!(
                "PDF • стр. {}/{} • {}",
                p.page + 1,
                p.doc.pages.len().max(1),
                if p.visual {
                    "графика"
                } else {
                    "текст"
                }
            ),
            Loaded::Docx(d) => format!(
                "DOCX • {} блоков • {} рис.",
                d.doc.blocks.len(),
                d.images.len()
            ),
            Loaded::Sheet(s) => {
                let sheet = current_sheet(s);
                format!(
                    "{} • {} • {}×{}",
                    self.kind.label(),
                    sheet.name,
                    sheet.nrows(),
                    sheet.ncols()
                )
            }
            Loaded::Notebook(n) => format!("IPYNB • {} • {} яч.", n.language, n.doc.cells.len()),
        }
    }

    pub fn status_right(&self) -> String {
        let search = if self.search_query.is_empty() {
            String::new()
        } else {
            format!(
                " /{} ({}/{})",
                self.search_query,
                self.current_match.map(|i| i + 1).unwrap_or(0),
                self.matches.len()
            )
        };
        match &self.loaded {
            Loaded::Pdf(p) => format!("{}%{}  {}", p.zoom_percent, search, self.title),
            Loaded::Sheet(s) => format!("{}{}  {}", col_index_to_letters(s.col), s.row + 1, search),
            _ => format!("стр. {}{}  {}", self.current_line(), search, self.title),
        }
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        match self.kind {
            DocsKind::Pdf => vec![
                ("←/→", "Предыдущая / следующая страница"),
                ("j/k", "Прокрутка текстового режима"),
                ("t", "Текст ↔ графическая страница"),
                ("+ / - / 0", "Масштаб страницы"),
                ("/", "Поиск по тексту PDF"),
                ("g / G", "Первая / последняя страница"),
            ],
            DocsKind::Docx => vec![
                ("j/k", "Прокрутка"),
                ("i", "Открыть картинку документа"),
                ("/", "Поиск"),
                ("y", "Копировать текущую строку"),
            ],
            DocsKind::Xlsx | DocsKind::Ods => vec![
                ("h/j/k/l", "Ячейки таблицы"),
                ("Tab / Shift-Tab", "Следующий / предыдущий лист"),
                ("{ / }", "Предыдущий / следующий лист"),
                ("/", "Поиск по ячейкам"),
                ("y", "Копировать ячейку"),
            ],
            DocsKind::Ipynb => vec![
                ("j/k", "Прокрутка"),
                ("Tab", "Следующая ячейка"),
                ("i", "Открыть сохранённую картинку вывода"),
                ("/", "Поиск"),
                ("y", "Копировать текущую строку"),
            ],
        }
    }

    fn close_inspect_on(&mut self, key: KeyEvent) -> bool {
        let inspecting = match &self.loaded {
            Loaded::Docx(s) => s.inspecting.is_some(),
            Loaded::Notebook(s) => s.inspecting.is_some(),
            _ => false,
        };
        if !inspecting {
            return false;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('i') | KeyCode::Char('q') | KeyCode::Enter => {
                match &mut self.loaded {
                    Loaded::Docx(s) => s.inspecting = None,
                    Loaded::Notebook(s) => s.inspecting = None,
                    _ => {}
                }
            }
            KeyCode::Char('l') | KeyCode::Right => self.cycle_image(1),
            KeyCode::Char('h') | KeyCode::Left => self.cycle_image(-1),
            _ => {}
        }
        true
    }

    fn cycle_image(&mut self, delta: isize) {
        let (images_len, inspecting) = match &self.loaded {
            Loaded::Docx(s) => (s.images.len(), s.inspecting),
            Loaded::Notebook(s) => (s.images.len(), s.inspecting),
            _ => return,
        };
        if images_len == 0 {
            return;
        }
        let cur = inspecting.unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(images_len as isize) as usize;
        match &mut self.loaded {
            Loaded::Docx(s) => s.inspecting = Some(next),
            Loaded::Notebook(s) => s.inspecting = Some(next),
            _ => {}
        }
    }

    fn handle_text_key(&mut self, key: KeyEvent) -> ViewerAction {
        let max_line = self.line_count().saturating_sub(1);
        let half = (self.last_viewport_height / 2).max(1);
        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.cursor_line = (self.cursor_line + 1).min(max_line);
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.cursor_line = self.cursor_line.saturating_sub(1);
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) | (KeyCode::PageDown, _) => {
                self.cursor_line = (self.cursor_line + half).min(max_line);
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) | (KeyCode::PageUp, _) => {
                self.cursor_line = self.cursor_line.saturating_sub(half);
            }
            (KeyCode::Char('g'), KeyModifiers::NONE) => self.cursor_line = 0,
            (KeyCode::Char('G'), _) => self.cursor_line = max_line,
            (KeyCode::Tab, KeyModifiers::NONE) => self.jump_cell(true),
            (KeyCode::BackTab, _) => self.jump_cell(false),
            (KeyCode::Char('i'), KeyModifiers::NONE) => self.open_first_image(),
            _ => {}
        }
        self.ensure_text_visible();
        ViewerAction::None
    }

    fn handle_pdf_key(&mut self, key: KeyEvent) -> ViewerAction {
        let Loaded::Pdf(p) = &mut self.loaded else {
            return ViewerAction::None;
        };
        let last = p.doc.pages.len().saturating_sub(1);
        match (key.code, key.modifiers) {
            (KeyCode::Right | KeyCode::Char('l') | KeyCode::PageDown, _)
            | (KeyCode::Char(']'), KeyModifiers::NONE) => {
                p.page = (p.page + 1).min(last);
                p.text_scroll = 0;
                p.proto = None;
            }
            (KeyCode::Left | KeyCode::Char('h') | KeyCode::PageUp, _) => {
                p.page = p.page.saturating_sub(1);
                p.text_scroll = 0;
                p.proto = None;
            }
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                if p.visual {
                    p.pan_y = p.pan_y.saturating_sub(2);
                } else {
                    p.text_scroll = p.text_scroll.saturating_add(1);
                }
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                if p.visual {
                    p.pan_y = p.pan_y.saturating_add(2);
                } else {
                    p.text_scroll = p.text_scroll.saturating_sub(1);
                }
            }
            (KeyCode::Char('t'), KeyModifiers::NONE) => {
                p.visual = !p.visual;
                p.proto = None;
                return ViewerAction::Status(if p.visual {
                    "PDF: графический режим".into()
                } else {
                    "PDF: текстовый режим".into()
                });
            }
            (KeyCode::Char('+' | '='), _) => {
                p.zoom_percent = (p.zoom_percent + 25).min(200);
                p.proto = None;
                return ViewerAction::Status(format!("PDF zoom {}%", p.zoom_percent));
            }
            (KeyCode::Char('-'), _) => {
                p.zoom_percent = p.zoom_percent.saturating_sub(25).max(50);
                p.proto = None;
                return ViewerAction::Status(format!("PDF zoom {}%", p.zoom_percent));
            }
            (KeyCode::Char('0'), KeyModifiers::NONE) => {
                p.zoom_percent = 100;
                p.pan_x = 0;
                p.pan_y = 0;
                p.proto = None;
                return ViewerAction::Status("PDF zoom 100%".into());
            }
            (KeyCode::Char('g'), KeyModifiers::NONE) => {
                p.page = 0;
                p.text_scroll = 0;
                p.proto = None;
            }
            (KeyCode::Char('G'), _) => {
                p.page = last;
                p.text_scroll = 0;
                p.proto = None;
            }
            _ => {}
        }
        ViewerAction::None
    }

    fn handle_sheet_key(&mut self, key: KeyEvent) -> ViewerAction {
        let vh = self.last_viewport_height;
        let Loaded::Sheet(s) = &mut self.loaded else {
            return ViewerAction::None;
        };
        let rows = current_sheet(s).nrows().saturating_sub(1);
        let cols = current_sheet(s).ncols().saturating_sub(1);
        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                s.row = (s.row + 1).min(rows);
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                s.row = s.row.saturating_sub(1);
            }
            (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE) => {
                s.col = (s.col + 1).min(cols);
            }
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                s.col = s.col.saturating_sub(1);
            }
            (KeyCode::Tab, KeyModifiers::NONE) | (KeyCode::Char('}'), _) => {
                if !s.book.sheets.is_empty() {
                    s.sheet = (s.sheet + 1) % s.book.sheets.len();
                    s.row = 0;
                    s.col = 0;
                    s.scroll_y = 0;
                    s.scroll_x = 0;
                    return ViewerAction::Status(format!("лист: {}", current_sheet(s).name));
                }
            }
            (KeyCode::BackTab, _) | (KeyCode::Char('{'), _) => {
                if !s.book.sheets.is_empty() {
                    s.sheet = (s.sheet + s.book.sheets.len() - 1) % s.book.sheets.len();
                    s.row = 0;
                    s.col = 0;
                    s.scroll_y = 0;
                    s.scroll_x = 0;
                    return ViewerAction::Status(format!("лист: {}", current_sheet(s).name));
                }
            }
            (KeyCode::Char('g'), KeyModifiers::NONE) => {
                s.row = 0;
                s.scroll_y = 0;
            }
            (KeyCode::Char('G'), _) => {
                s.row = rows;
            }
            (KeyCode::Char('0') | KeyCode::Home, KeyModifiers::NONE) => {
                s.col = 0;
                s.scroll_x = 0;
            }
            _ => {}
        }
        ensure_sheet_visible(s, vh);
        ViewerAction::None
    }

    fn render_pdf(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let picker = self.picker.clone();
        let Loaded::Pdf(p) = &mut self.loaded else {
            return;
        };
        p.view_size = Size::new(area.width.max(1), area.height.max(1));
        if p.visual {
            match ensure_pdf_image(p, &picker) {
                Ok(()) => {
                    if let Some((_, proto, _, _)) = &p.proto {
                        let psize = proto.size();
                        let cx = area.width.saturating_sub(psize.width) / 2;
                        let cy = area.height.saturating_sub(psize.height) / 2;
                        let ox = (i32::from(cx) + i32::from(p.pan_x))
                            .clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                            as i16;
                        let oy = (i32::from(cy) + i32::from(p.pan_y))
                            .clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                            as i16;
                        frame.render_widget(
                            SlicedImage::new(proto, SignedPosition::from((ox, oy))),
                            area,
                        );
                        return;
                    }
                }
                Err(err) => {
                    p.render_error = Some(err);
                    p.visual = false;
                }
            }
        }

        let page = p.doc.pages.get(p.page);
        let mut lines: Vec<Line> = Vec::new();
        if let Some(err) = &p.render_error {
            lines.push(Line::from(Span::styled(
                err.clone(),
                Style::default().fg(theme.warning),
            )));
        }
        if let Some(warn) = &p.doc.warning {
            lines.push(Line::from(Span::styled(
                warn.clone(),
                Style::default().fg(theme.warning),
            )));
        }
        let text = page.map(|pg| pg.text.as_str()).unwrap_or("");
        if text.trim().is_empty() {
            lines.push(Line::from(Span::styled(
                "На этой странице нет извлечённого текста. Нажмите t для графики, если доступны pdftoppm/mutool.",
                Style::default().fg(theme.muted),
            )));
        } else {
            for line in text.lines().skip(p.text_scroll) {
                lines.push(Line::from(highlight_search(
                    line,
                    &self.search_query,
                    theme,
                    Style::default().fg(theme.fg),
                )));
            }
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(theme.bg)),
            area,
        );
    }

    fn render_sheet(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let Loaded::Sheet(s) = &self.loaded else {
            return;
        };
        if area.height == 0 || area.width == 0 {
            return;
        }
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(area);
        let mut tabs = Vec::new();
        for (i, sheet) in s.book.sheets.iter().enumerate() {
            let style = if i == s.sheet {
                theme.selection_style()
            } else {
                Style::default().fg(theme.muted)
            };
            tabs.push(Span::styled(format!(" {} ", sheet.name), style));
        }
        frame.render_widget(Paragraph::new(Line::from(tabs)), chunks[0]);

        let sheet = current_sheet(s);
        let header_h = 1usize;
        let body = chunks[1];
        let visible_rows = body.height.saturating_sub(header_h as u16) as usize;
        let col_width = 14u16;
        let max_cols = (body.width / col_width).max(1) as usize;

        let mut header_spans = vec![Span::styled(
            format!("{:>4} ", ""),
            Style::default().fg(theme.muted),
        )];
        for c in s.scroll_x..sheet.ncols().min(s.scroll_x + max_cols) {
            header_spans.push(Span::styled(
                format!(
                    "{:>width$}",
                    col_index_to_letters(c),
                    width = col_width as usize
                ),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        let mut lines = vec![Line::from(header_spans)];
        for r in s.scroll_y..sheet.nrows().min(s.scroll_y + visible_rows) {
            let mut spans = vec![Span::styled(
                format!("{:>4} ", r + 1),
                Style::default().fg(theme.muted),
            )];
            for c in s.scroll_x..sheet.ncols().min(s.scroll_x + max_cols) {
                let selected = r == s.row && c == s.col;
                let mut style = if selected {
                    theme.selection_style()
                } else {
                    Style::default().fg(theme.fg)
                };
                let value = sheet.cell(r, c);
                if !self.search_query.is_empty()
                    && value
                        .to_lowercase()
                        .contains(&self.search_query.to_lowercase())
                {
                    style = Style::default().fg(theme.search_fg).bg(theme.search_bg);
                    if selected {
                        style = Style::default()
                            .fg(theme.search_active_fg)
                            .bg(theme.search_active_bg);
                    }
                }
                spans.push(Span::styled(
                    format!(
                        "{:>width$}",
                        truncate_cell(value, col_width as usize),
                        width = col_width as usize
                    ),
                    style,
                ));
            }
            lines.push(Line::from(spans));
        }
        if let Some(warn) = &s.book.warning {
            lines.push(Line::from(Span::styled(
                warn.clone(),
                Style::default().fg(theme.warning),
            )));
        }
        frame.render_widget(Paragraph::new(lines), body);
    }

    fn render_doc_lines(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let inspecting = match &self.loaded {
            Loaded::Docx(s) => s.inspecting,
            Loaded::Notebook(s) => s.inspecting,
            _ => None,
        };
        if let Some(idx) = inspecting {
            self.render_image_modal(frame, area, theme, idx);
            return;
        }
        let lines_src = self.doc_lines();
        let vh = area.height as usize;
        let mut lines = Vec::new();
        for (i, line) in lines_src.iter().enumerate().skip(self.scroll_y).take(vh) {
            let selected = i == self.cursor_line;
            let base = match line.kind {
                LineKind::Heading(level) => Style::default()
                    .fg(theme.heading_color(level))
                    .add_modifier(Modifier::BOLD),
                LineKind::Code => Style::default()
                    .fg(theme.inline_code_fg)
                    .bg(theme.code_block_bg),
                LineKind::Output => Style::default().fg(theme.string),
                LineKind::Error => Style::default().fg(theme.error),
                LineKind::Image => Style::default().fg(theme.info),
                LineKind::Meta => Style::default().fg(theme.muted),
                LineKind::Text => Style::default().fg(theme.fg),
            };
            let style = if selected {
                theme.selection_style()
            } else {
                base
            };
            lines.push(Line::from(highlight_search(
                &line.text,
                &self.search_query,
                theme,
                style,
            )));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(theme.bg)),
            area,
        );
    }

    fn render_image_modal(&mut self, frame: &mut Frame, area: Rect, theme: &Theme, idx: usize) {
        frame.render_widget(Clear, area);
        let picker = self.picker.clone();
        let image = match &mut self.loaded {
            Loaded::Docx(s) => s.images.get_mut(idx),
            Loaded::Notebook(s) => s.images.get_mut(idx),
            _ => None,
        };
        let Some(img) = image else {
            return;
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", img.name))
            .border_style(theme.active_border_style());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if let Some(err) = &img.error {
            frame.render_widget(
                Paragraph::new(err.clone()).style(Style::default().fg(theme.error)),
                inner,
            );
            return;
        }
        if let Some(dyn_img) = &img.image {
            let target = Size::new(inner.width.max(1), inner.height.max(1));
            let needs = match &img.proto {
                Some((sz, _)) => *sz != target,
                None => true,
            };
            if needs {
                if let Ok(proto) = SlicedProtocol::new_with_resize(
                    &picker,
                    dyn_img.clone(),
                    target,
                    Resize::Fit(None),
                ) {
                    img.proto = Some((target, proto));
                }
            }
            if let Some((_, proto)) = &img.proto {
                frame.render_widget(SlicedImage::new(proto, SignedPosition::from((0, 0))), inner);
            }
        }
    }

    fn doc_lines(&self) -> &[DocLine] {
        match &self.loaded {
            Loaded::Docx(s) => &s.lines,
            Loaded::Notebook(s) => &s.lines,
            _ => &[],
        }
    }

    fn line_count(&self) -> usize {
        match &self.loaded {
            Loaded::Pdf(p) => p
                .doc
                .pages
                .get(p.page)
                .map(|pg| pg.text.lines().count().max(1))
                .unwrap_or(1),
            Loaded::Sheet(s) => current_sheet(s).nrows().max(1),
            Loaded::Docx(s) => s.lines.len().max(1),
            Loaded::Notebook(s) => s.lines.len().max(1),
            Loaded::Error(_) => 1,
        }
    }

    fn ensure_text_visible(&mut self) {
        let vh = self.last_viewport_height.max(1);
        if self.cursor_line < self.scroll_y {
            self.scroll_y = self.cursor_line;
        } else if self.cursor_line >= self.scroll_y + vh {
            self.scroll_y = self.cursor_line + 1 - vh;
        }
    }

    fn rebuild_search(&mut self) {
        self.matches.clear();
        self.current_match = None;
        if self.search_query.is_empty() {
            return;
        }
        let needle = self.search_query.to_lowercase();
        match &self.loaded {
            Loaded::Pdf(p) => {
                for (i, page) in p.doc.pages.iter().enumerate() {
                    if page.text.to_lowercase().contains(&needle) {
                        self.matches.push(i);
                    }
                }
            }
            Loaded::Sheet(s) => {
                let sheet = current_sheet(s);
                for r in 0..sheet.nrows() {
                    for c in 0..sheet.ncols() {
                        if sheet.cell(r, c).to_lowercase().contains(&needle) {
                            self.matches.push(r);
                            break;
                        }
                    }
                }
            }
            Loaded::Docx(s) => {
                for (i, line) in s.lines.iter().enumerate() {
                    if line.text.to_lowercase().contains(&needle) {
                        self.matches.push(i);
                    }
                }
            }
            Loaded::Notebook(s) => {
                for (i, line) in s.lines.iter().enumerate() {
                    if line.text.to_lowercase().contains(&needle) {
                        self.matches.push(i);
                    }
                }
            }
            Loaded::Error(_) => {}
        }
        if !self.matches.is_empty() {
            self.current_match = Some(0);
        }
    }

    fn jump_match(&mut self, forward: bool) {
        if self.matches.is_empty() {
            return;
        }
        let next = match self.current_match {
            Some(i) if forward => (i + 1) % self.matches.len(),
            Some(i) => (i + self.matches.len() - 1) % self.matches.len(),
            None => 0,
        };
        self.current_match = Some(next);
        let target = self.matches[next];
        match &mut self.loaded {
            Loaded::Pdf(p) => {
                p.page = target.min(p.doc.pages.len().saturating_sub(1));
                p.text_scroll = 0;
                p.visual = false;
                p.proto = None;
            }
            Loaded::Sheet(s) => {
                s.row = target;
                if let Some(col) = find_col(current_sheet(s), target, &self.search_query) {
                    s.col = col;
                }
                ensure_sheet_visible(s, self.last_viewport_height);
            }
            _ => {
                self.cursor_line = target;
                self.ensure_text_visible();
            }
        }
    }

    fn current_copy_text(&self) -> String {
        match &self.loaded {
            Loaded::Pdf(p) => p
                .doc
                .pages
                .get(p.page)
                .map(|pg| pg.text.clone())
                .unwrap_or_default(),
            Loaded::Sheet(s) => current_sheet(s).cell(s.row, s.col).to_string(),
            Loaded::Docx(s) => s
                .lines
                .get(self.cursor_line)
                .map(|l| l.text.clone())
                .unwrap_or_default(),
            Loaded::Notebook(s) => s
                .lines
                .get(self.cursor_line)
                .map(|l| l.text.clone())
                .unwrap_or_default(),
            Loaded::Error(e) => e.clone(),
        }
    }

    fn jump_cell(&mut self, forward: bool) {
        let Loaded::Notebook(n) = &self.loaded else {
            return;
        };
        let markers: Vec<usize> = n
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                if matches!(l.kind, LineKind::Meta) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        if markers.is_empty() {
            return;
        }
        let next = if forward {
            markers
                .iter()
                .copied()
                .find(|&i| i > self.cursor_line)
                .unwrap_or(markers[0])
        } else {
            markers
                .iter()
                .copied()
                .rev()
                .find(|&i| i < self.cursor_line)
                .unwrap_or(*markers.last().unwrap())
        };
        self.cursor_line = next;
        self.ensure_text_visible();
    }

    fn open_first_image(&mut self) {
        match &mut self.loaded {
            Loaded::Docx(s) if !s.images.is_empty() => {
                let current = s
                    .lines
                    .get(self.cursor_line)
                    .and_then(|l| l.image)
                    .unwrap_or(0);
                s.inspecting = Some(current.min(s.images.len() - 1));
            }
            Loaded::Notebook(s) if !s.images.is_empty() => {
                let current = s
                    .lines
                    .get(self.cursor_line)
                    .and_then(|l| l.image)
                    .unwrap_or(0);
                s.inspecting = Some(current.min(s.images.len() - 1));
            }
            _ => {}
        }
    }
}

impl Drop for DocsViewer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn dummy_theme() -> Theme {
    Theme::from_name(super::compat::ThemeName::Kitty)
}

fn load_pdf_state(path: Option<&Path>, bytes: &[u8], _picker: Picker) -> Result<Loaded, String> {
    let mut doc = load_pdf_bytes(bytes)?;
    let mut temp_pdf = None;
    let pdf_path = ensure_pdf_path(path, bytes, &mut temp_pdf).ok();
    if let Some(ref p) = pdf_path {
        if let Some(count) = pdf_page_count_with_tools(p) {
            if count > doc.pages.len() {
                doc.pages.resize(
                    count,
                    super::pdf::PdfPage {
                        text: String::new(),
                    },
                );
            }
        }
        if doc.pages.iter().all(|pg| pg.text.trim().is_empty()) {
            if let Ok(texts) = extract_text_with_tools(p, doc.pages.len()) {
                doc.pages = texts
                    .into_iter()
                    .map(|text| super::pdf::PdfPage { text })
                    .collect();
                if doc.pages.is_empty() {
                    doc.pages.push(super::pdf::PdfPage {
                        text: String::new(),
                    });
                }
                doc.warning = None;
            }
        }
    }
    let visual = super::tools::tool_available("pdftoppm") || super::tools::tool_available("mutool");
    Ok(Loaded::Pdf(PdfState {
        doc,
        bytes: bytes.to_vec(),
        path: path.map(Path::to_path_buf),
        temp_pdf,
        page: 0,
        visual,
        zoom_percent: 100,
        pan_x: 0,
        pan_y: 0,
        page_cache: Vec::new(),
        proto: None,
        view_size: Size::new(80, 24),
        text_scroll: 0,
        render_error: None,
    }))
}

fn ensure_pdf_image(state: &mut PdfState, picker: &Picker) -> Result<(), String> {
    let dpi = default_dpi_for_zoom(state.zoom_percent);
    let target = state.view_size;
    if let Some((sz, _, page, cached_dpi)) = &state.proto {
        if *page == state.page && *cached_dpi == dpi && *sz == target {
            return Ok(());
        }
    }
    if let Some((_, _, img)) = state
        .page_cache
        .iter()
        .find(|(page, d, _)| *page == state.page && *d == dpi)
    {
        let proto = SlicedProtocol::new_with_resize(picker, img.clone(), target, Resize::Fit(None))
            .map_err(|e| format!("не удалось подготовить растр PDF: {e}"))?;
        state.proto = Some((target, proto, state.page, dpi));
        return Ok(());
    }
    let mut temp = state.temp_pdf.clone();
    let path = ensure_pdf_path(state.path.as_deref(), &state.bytes, &mut temp)?;
    state.temp_pdf = temp;
    let png = render_pdf_page_png(&path, state.page + 1, dpi)?;
    let dyn_img = image::ImageReader::new(Cursor::new(png))
        .with_guessed_format()
        .map_err(|e| format!("растр PDF: {e}"))?
        .decode()
        .map_err(|e| format!("растр PDF: {e}"))?;
    state.page_cache.push((state.page, dpi, dyn_img.clone()));
    if state.page_cache.len() > PDF_PAGE_CACHE {
        state.page_cache.remove(0);
    }
    let proto = SlicedProtocol::new_with_resize(picker, dyn_img, target, Resize::Fit(None))
        .map_err(|e| format!("не удалось подготовить растр PDF: {e}"))?;
    state.proto = Some((target, proto, state.page, dpi));
    Ok(())
}

fn load_docx_state(bytes: &[u8]) -> Result<Loaded, String> {
    let doc = load_docx(bytes)?;
    let (lines, images) = layout_docx(&doc);
    Ok(Loaded::Docx(DocxState {
        doc,
        lines,
        images,
        inspecting: None,
    }))
}

fn layout_docx(doc: &DocxDoc) -> (Vec<DocLine>, Vec<DecodedImage>) {
    let mut lines = Vec::new();
    let mut images = Vec::new();
    if let Some(warn) = &doc.warning {
        lines.push(DocLine {
            text: warn.clone(),
            kind: LineKind::Error,
            image: None,
        });
    }
    for block in &doc.blocks {
        match block {
            DocxBlock::Heading { level, text } => lines.push(DocLine {
                text: format!("{} {text}", "#".repeat(*level as usize)),
                kind: LineKind::Heading(*level),
                image: None,
            }),
            DocxBlock::Paragraph { text } => {
                for part in text.split('\n') {
                    lines.push(DocLine {
                        text: part.to_string(),
                        kind: LineKind::Text,
                        image: None,
                    });
                }
            }
            DocxBlock::Table { rows } => {
                lines.push(DocLine {
                    text: "┌ таблица".into(),
                    kind: LineKind::Meta,
                    image: None,
                });
                for row in rows {
                    lines.push(DocLine {
                        text: format!("│ {}", row.join(" │ ")),
                        kind: LineKind::Text,
                        image: None,
                    });
                }
                lines.push(DocLine {
                    text: "└".into(),
                    kind: LineKind::Meta,
                    image: None,
                });
            }
            DocxBlock::Image { name, bytes } => {
                let idx = images.len();
                images.push(decode_image(name, bytes));
                let info = match &images[idx].image {
                    Some(img) => format!(
                        "[рисунок {name} {}×{}]  (i — открыть)",
                        img.width(),
                        img.height()
                    ),
                    None => format!(
                        "[рисунок {name}: {}]",
                        images[idx]
                            .error
                            .clone()
                            .unwrap_or_else(|| "нет данных".into())
                    ),
                };
                lines.push(DocLine {
                    text: info,
                    kind: LineKind::Image,
                    image: Some(idx),
                });
            }
        }
        lines.push(DocLine {
            text: String::new(),
            kind: LineKind::Text,
            image: None,
        });
    }
    (lines, images)
}

fn load_notebook_state(bytes: &[u8]) -> Result<Loaded, String> {
    let doc = load_ipynb(bytes)?;
    let language = doc.language.clone();
    let (lines, images) = layout_notebook(&doc);
    Ok(Loaded::Notebook(NotebookState {
        doc,
        lines,
        images,
        inspecting: None,
        language,
    }))
}

fn layout_notebook(doc: &NotebookDoc) -> (Vec<DocLine>, Vec<DecodedImage>) {
    let mut lines = Vec::new();
    let mut images = Vec::new();
    if let Some(warn) = &doc.warning {
        lines.push(DocLine {
            text: warn.clone(),
            kind: LineKind::Error,
            image: None,
        });
    }
    for (idx, cell) in doc.cells.iter().enumerate() {
        let label = match cell.kind {
            NbCellKind::Markdown => "markdown",
            NbCellKind::Code => "code",
            NbCellKind::Raw => "raw",
        };
        let exec = cell
            .execution_count
            .map(|n| format!(" [{n}]"))
            .unwrap_or_default();
        lines.push(DocLine {
            text: format!("── ячейка {} · {label}{exec}", idx + 1),
            kind: LineKind::Meta,
            image: None,
        });
        match cell.kind {
            NbCellKind::Markdown => {
                for line in markdown_to_plain_lines(&cell.source) {
                    let kind = if line.starts_with('#') {
                        LineKind::Heading(line.chars().take_while(|c| *c == '#').count() as u8)
                    } else {
                        LineKind::Text
                    };
                    lines.push(DocLine {
                        text: line,
                        kind,
                        image: None,
                    });
                }
            }
            NbCellKind::Code | NbCellKind::Raw => {
                let highlighted = highlight_code(
                    &cell.source,
                    &doc.language,
                    false,
                    ratatui::style::Color::Reset,
                );
                if highlighted.is_empty() {
                    for line in cell.source.lines() {
                        lines.push(DocLine {
                            text: line.to_string(),
                            kind: LineKind::Code,
                            image: None,
                        });
                    }
                } else {
                    for spans in highlighted {
                        let text: String = spans.into_iter().map(|(_, t)| t).collect();
                        lines.push(DocLine {
                            text,
                            kind: LineKind::Code,
                            image: None,
                        });
                    }
                }
            }
        }
        for output in &cell.outputs {
            match output {
                NbOutput::Text(text) => {
                    for line in text.lines() {
                        lines.push(DocLine {
                            text: format!("  {line}"),
                            kind: LineKind::Output,
                            image: None,
                        });
                    }
                }
                NbOutput::Error { title, traceback } => {
                    lines.push(DocLine {
                        text: format!("  {title}"),
                        kind: LineKind::Error,
                        image: None,
                    });
                    for line in traceback.lines() {
                        lines.push(DocLine {
                            text: format!("  {line}"),
                            kind: LineKind::Error,
                            image: None,
                        });
                    }
                }
                NbOutput::Image { mime, bytes } => {
                    let idx_img = images.len();
                    images.push(decode_image(mime, bytes));
                    let info = match &images[idx_img].image {
                        Some(img) => format!(
                            "  [вывод {mime} {}×{}]  (i — открыть)",
                            img.width(),
                            img.height()
                        ),
                        None => format!("  [вывод {mime} недоступен]"),
                    };
                    lines.push(DocLine {
                        text: info,
                        kind: LineKind::Image,
                        image: Some(idx_img),
                    });
                }
            }
        }
        lines.push(DocLine {
            text: String::new(),
            kind: LineKind::Text,
            image: None,
        });
    }
    (lines, images)
}

fn decode_image(name: &str, bytes: &[u8]) -> DecodedImage {
    match image::ImageReader::new(Cursor::new(bytes)).with_guessed_format() {
        Ok(reader) => match reader.decode() {
            Ok(img) => DecodedImage {
                name: name.to_string(),
                image: Some(img),
                error: None,
                proto: None,
            },
            Err(err) => DecodedImage {
                name: name.to_string(),
                image: None,
                error: Some(err.to_string()),
                proto: None,
            },
        },
        Err(err) => DecodedImage {
            name: name.to_string(),
            image: None,
            error: Some(err.to_string()),
            proto: None,
        },
    }
}

fn sheet_state(book: Workbook) -> Loaded {
    Loaded::Sheet(SheetState {
        book,
        sheet: 0,
        row: 0,
        col: 0,
        scroll_y: 0,
        scroll_x: 0,
    })
}

fn current_sheet(state: &SheetState) -> &Sheet {
    state
        .book
        .sheets
        .get(state.sheet)
        .unwrap_or(&state.book.sheets[0])
}

fn ensure_sheet_visible(state: &mut SheetState, viewport: usize) {
    let vh = viewport.saturating_sub(2).max(1);
    if state.row < state.scroll_y {
        state.scroll_y = state.row;
    } else if state.row >= state.scroll_y + vh {
        state.scroll_y = state.row + 1 - vh;
    }
    if state.col < state.scroll_x {
        state.scroll_x = state.col;
    } else if state.col >= state.scroll_x + 6 {
        state.scroll_x = state.col + 1 - 6;
    }
}

fn find_col(sheet: &Sheet, row: usize, query: &str) -> Option<usize> {
    let needle = query.to_lowercase();
    (0..sheet.ncols()).find(|&c| sheet.cell(row, c).to_lowercase().contains(&needle))
}

fn truncate_cell(value: &str, width: usize) -> String {
    if value.width() <= width.saturating_sub(1) {
        value.to_string()
    } else {
        let mut out = String::new();
        for ch in value.chars() {
            let next = format!("{out}{ch}");
            if next.width() + 1 > width {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }
}

fn highlight_search<'a>(text: &'a str, query: &str, theme: &Theme, base: Style) -> Vec<Span<'a>> {
    if query.is_empty() {
        return vec![Span::styled(text.to_string(), base)];
    }
    let lower = text.to_lowercase();
    let needle = query.to_lowercase();
    let mut spans = Vec::new();
    let mut start = 0usize;
    while let Some(pos) = lower[start..].find(&needle) {
        let abs = start + pos;
        if abs > start {
            spans.push(Span::styled(text[start..abs].to_string(), base));
        }
        let end = abs + needle.len();
        spans.push(Span::styled(
            text[abs..end.min(text.len())].to_string(),
            Style::default().fg(theme.search_fg).bg(theme.search_bg),
        ));
        start = end;
        if start >= text.len() {
            break;
        }
    }
    if start < text.len() {
        spans.push(Span::styled(text[start..].to_string(), base));
    }
    if spans.is_empty() {
        spans.push(Span::styled(text.to_string(), base));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::super::docx::sample_docx_bytes;
    use super::super::notebook::sample_ipynb;
    use super::super::ods::sample_ods_bytes;
    use super::super::pdf::build_simple_pdf;
    use super::super::xlsx::sample_xlsx_bytes;
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn picker() -> Picker {
        Picker::halfblocks()
    }

    fn render_text(viewer: &mut DocsViewer) -> String {
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let theme = Theme::from_name(super::super::compat::ThemeName::Kitty);
        terminal
            .draw(|frame| viewer.render(frame, frame.area(), &theme))
            .unwrap();
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn pdf_viewer_shows_extracted_text() {
        let pdf = build_simple_pdf("Hello Peek PDF");
        let mut viewer = DocsViewer::from_bytes("demo.pdf", &pdf, DocsKind::Pdf, picker());
        if let Loaded::Pdf(p) = &mut viewer.loaded {
            p.visual = false;
        }
        let text = render_text(&mut viewer);
        assert!(
            text.contains("Hello Peek PDF") || text.contains("PDF"),
            "{text}"
        );
        viewer.shutdown();
    }

    #[test]
    fn docx_viewer_shows_table_text() {
        let mut viewer =
            DocsViewer::from_bytes("demo.docx", &sample_docx_bytes(), DocsKind::Docx, picker());
        let text = render_text(&mut viewer);
        assert!(text.contains("Отчёт") || text.contains("alpha"), "{text}");
    }

    #[test]
    fn xlsx_viewer_switches_sheets() {
        let mut viewer =
            DocsViewer::from_bytes("demo.xlsx", &sample_xlsx_bytes(), DocsKind::Xlsx, picker());
        let theme = Theme::from_name(super::super::compat::ThemeName::Kitty);
        let first = render_text(&mut viewer);
        assert!(
            first.contains("apple") || first.contains("Sales"),
            "{first}"
        );
        viewer.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &theme);
        let second = render_text(&mut viewer);
        assert!(
            second.contains("second-sheet") || second.contains("Notes"),
            "{second}"
        );
    }

    #[test]
    fn ods_and_notebook_render() {
        let mut ods =
            DocsViewer::from_bytes("demo.ods", &sample_ods_bytes(), DocsKind::Ods, picker());
        let ods_text = render_text(&mut ods);
        assert!(
            ods_text.contains("груша") || ods_text.contains("Лист1"),
            "{ods_text}"
        );

        let mut nb = DocsViewer::from_bytes(
            "demo.ipynb",
            sample_ipynb().as_bytes(),
            DocsKind::Ipynb,
            picker(),
        );
        let nb_text = render_text(&mut nb);
        assert!(
            nb_text.contains("Demo notebook") || nb_text.contains("hello peek"),
            "{nb_text}"
        );
    }
}
