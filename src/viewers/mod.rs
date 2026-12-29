pub mod csv;
pub mod editor;
pub mod fallback;
pub mod image;
pub mod markdown;
pub mod text;
pub mod tree;

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui_image::picker::Picker;

use crate::data::viewers::{ArchiveViewer, EnvViewer, HexViewer, SqliteViewer};
use crate::diff::{DiffRequest, DiffViewer};
use crate::docs::{DocsKind, DocsViewer};
use crate::format::Format;
use crate::highlight::detect_code_language;
use crate::host::{GutterMark, StdinPump};
use crate::limits::Limits;
use crate::logs::LogViewer;
use crate::nav::NavViewer;
use crate::open::OpenRequest;
use crate::theme::Theme;

use self::csv::CsvViewer;
use self::editor::InlineEditor;
use self::fallback::{MessageViewer, WindowTextViewer};
use self::image::ImageViewer;
use self::markdown::MarkdownViewer;
use self::text::TextViewer;
use self::tree::TreeViewer;

#[derive(Debug, Clone)]
pub enum ViewerAction {
    None,
    Copy { label: String, text: String },
    Status(String),
    Open(OpenRequest),
    OpenUrl(String),
    Jump { line: usize, column: Option<usize> },
    SetMarks(Vec<GutterMark>),
}

pub enum Viewer {
    Markdown(Box<MarkdownViewer>),
    Csv(Box<CsvViewer>),
    Tree(Box<TreeViewer>),
    Image(Box<ImageViewer>),
    Text(Box<TextViewer>),
    Hex(Box<HexViewer>),
    Directory(Box<NavViewer>),
    Message(Box<MessageViewer>),
    Log(Box<LogViewer>),
    WindowText(Box<WindowTextViewer>),
    Diff(Box<DiffViewer>),
    Docs(Box<DocsViewer>),
    Archive(Box<ArchiveViewer>),
    Sqlite(Box<SqliteViewer>),
    Env(Box<EnvViewer>),
}

impl Viewer {
    pub fn from_content(
        content: &str,
        format: Format,
        base_dir: Option<&Path>,
        picker: Picker,
        full_width: bool,
    ) -> Self {
        Self::from_content_with_path(content, format, None, base_dir, picker, full_width)
    }

    pub fn from_content_with_path(
        content: &str,
        format: Format,
        path: Option<&Path>,
        base_dir: Option<&Path>,
        picker: Picker,
        full_width: bool,
    ) -> Self {
        match format {
            Format::Markdown => {
                let mut viewer = MarkdownViewer::new(content, base_dir, picker, full_width);
                if let Some(p) = path {
                    viewer.set_source_path(p.to_path_buf());
                }
                Viewer::Markdown(Box::new(viewer))
            }
            Format::Csv => Viewer::Csv(Box::new(CsvViewer::new(content, false))),
            Format::Tsv => Viewer::Csv(Box::new(CsvViewer::new(content, true))),
            Format::Json | Format::Jsonl | Format::Yaml | Format::Toml => {
                Viewer::Tree(Box::new(TreeViewer::new(content, format)))
            }
            Format::Image | Format::Svg | Format::Audio | Format::Video => {
                if let Some(p) = path {
                    Viewer::Image(Box::new(ImageViewer::from_file(p, picker)))
                } else {
                    Viewer::Image(Box::new(ImageViewer::from_bytes(
                        content.as_bytes(),
                        picker,
                    )))
                }
            }
            Format::Text => {
                let (lang, badge) = detect_code_language(path, content);
                Viewer::Text(Box::new(TextViewer::new_with_badge(content, &lang, &badge)))
            }
            Format::Log => {
                if let Some(p) = path {
                    Viewer::Log(Box::new(LogViewer::from_log_file(p, &Limits::default())))
                } else {
                    Viewer::Log(Box::new(LogViewer::from_bytes(
                        "log",
                        content.as_bytes(),
                        &Limits::default(),
                    )))
                }
            }
            Format::Env => Viewer::Env(Box::new(EnvViewer::new(content))),
            Format::Directory => {
                if let Some(p) = path {
                    Viewer::Directory(Box::new(NavViewer::new(p)))
                } else {
                    Viewer::Message(Box::new(MessageViewer::new(
                        "DIR",
                        "Directory view needs a local path",
                    )))
                }
            }
            Format::Hex => {
                Viewer::Hex(Box::new(HexViewer::from_bytes(content.as_bytes().to_vec())))
            }
            Format::Diff | Format::Git | Format::Blame | Format::History => {
                let (lang, badge) = detect_code_language(path, content);
                Viewer::Text(Box::new(TextViewer::new_with_badge(content, &lang, &badge)))
            }
            Format::Pdf | Format::Docx | Format::Xlsx | Format::Ods | Format::Ipynb => {
                let kind = DocsKind::from_format(format).unwrap_or(DocsKind::Pdf);
                if let Some(p) = path {
                    Viewer::Docs(Box::new(DocsViewer::from_path(p, kind, picker)))
                } else {
                    Viewer::Docs(Box::new(DocsViewer::from_bytes(
                        format.label(),
                        content.as_bytes(),
                        kind,
                        picker,
                    )))
                }
            }
            Format::Archive => {
                if let Some(p) = path {
                    Viewer::Archive(Box::new(ArchiveViewer::open(p.to_path_buf())))
                } else {
                    Viewer::Message(Box::new(MessageViewer::new(
                        "ARCH",
                        "Archive view needs a local archive path",
                    )))
                }
            }
            Format::Sqlite => {
                if let Some(p) = path {
                    Viewer::Sqlite(Box::new(SqliteViewer::open(p.to_path_buf())))
                } else {
                    Viewer::Message(Box::new(MessageViewer::new(
                        "SQLI",
                        "SQLite view needs a local database path",
                    )))
                }
            }
        }
    }

    pub fn from_bytes(
        bytes: &[u8],
        format: Format,
        title: &str,
        path: Option<&Path>,
        base_dir: Option<&Path>,
        picker: Picker,
        full_width: bool,
    ) -> Self {
        match format {
            Format::Image | Format::Svg | Format::Audio | Format::Video => {
                if let Some(p) = path {
                    Viewer::Image(Box::new(ImageViewer::from_file(p, picker)))
                } else {
                    Viewer::Image(Box::new(ImageViewer::from_bytes(bytes, picker)))
                }
            }
            Format::Hex => Viewer::Hex(Box::new(HexViewer::from_bytes(bytes.to_vec()))),
            Format::Pdf | Format::Docx | Format::Xlsx | Format::Ods | Format::Ipynb => {
                let kind = DocsKind::from_format(format).unwrap_or(DocsKind::Pdf);
                if let Some(p) = path {
                    Viewer::Docs(Box::new(DocsViewer::from_path(p, kind, picker)))
                } else {
                    Viewer::Docs(Box::new(DocsViewer::from_bytes(title, bytes, kind, picker)))
                }
            }
            Format::Archive => {
                if let Some(p) = path {
                    Viewer::Archive(Box::new(ArchiveViewer::open(p.to_path_buf())))
                } else if let Ok(tmp) = materialize_temp(bytes, "zip") {
                    Viewer::Archive(Box::new(ArchiveViewer::open(tmp)))
                } else {
                    Viewer::Message(Box::new(MessageViewer::new(
                        "ARCH",
                        "Cannot materialize archive snapshot",
                    )))
                }
            }
            Format::Sqlite => {
                if let Some(p) = path {
                    Viewer::Sqlite(Box::new(SqliteViewer::open(p.to_path_buf())))
                } else if let Ok(tmp) = materialize_temp(bytes, "sqlite") {
                    Viewer::Sqlite(Box::new(SqliteViewer::open(tmp)))
                } else {
                    Viewer::Message(Box::new(MessageViewer::new(
                        "SQLI",
                        "Cannot materialize SQLite snapshot",
                    )))
                }
            }
            other => match std::str::from_utf8(bytes) {
                Ok(text) => {
                    Self::from_content_with_path(text, other, path, base_dir, picker, full_width)
                }
                Err(_) => Viewer::Hex(Box::new(HexViewer::from_bytes(bytes.to_vec()))),
            },
        }
    }

    pub fn is_tree(&self) -> bool {
        matches!(self, Viewer::Tree(_))
    }

    pub fn is_image(&self) -> bool {
        matches!(self, Viewer::Image(_))
    }

    pub fn is_markdown(&self) -> bool {
        matches!(self, Viewer::Markdown(_))
    }

    pub fn markdown_source(&self) -> Option<&str> {
        match self {
            Viewer::Markdown(v) => Some(v.source()),
            _ => None,
        }
    }

    pub fn markdown_has_history_back(&self) -> bool {
        matches!(self, Viewer::Markdown(v) if v.has_history_back())
    }

    pub fn markdown_has_history_forward(&self) -> bool {
        matches!(self, Viewer::Markdown(v) if v.has_history_forward())
    }

    pub fn current_line(&self) -> usize {
        match self {
            Viewer::Markdown(v) => v.scroll_y + 1,
            Viewer::Csv(v) => v.current_line(),
            Viewer::Tree(v) => v.current_line(),
            Viewer::Image(_) => 1,
            Viewer::Text(v) => v.cursor_line + 1,
            Viewer::Hex(v) => v.current_line(),
            Viewer::Directory(v) => v.current_line(),
            Viewer::Message(v) => v.current_line(),
            Viewer::Log(v) => v.current_line(),
            Viewer::WindowText(v) => v.current_line(),
            Viewer::Diff(v) => v.current_line(),
            Viewer::Docs(v) => v.current_line(),
            Viewer::Archive(v) => v.current_line(),
            Viewer::Sqlite(v) => v.current_line(),
            Viewer::Env(v) => v.current_line(),
        }
    }

    pub fn display_badge(&self, format: Format) -> String {
        match self {
            Viewer::Text(v) => v.lang_badge().to_string(),
            Viewer::Image(v) => v.format_label().to_string(),
            _ => format.label().to_string(),
        }
    }

    pub fn syntax_lang(&self, format: Format) -> String {
        match self {
            Viewer::Text(v) => v.syntax_lang().to_string(),
            _ => format.syntax_extension().to_string(),
        }
    }

    pub fn is_capturing_input(&self) -> bool {
        match self {
            Viewer::Markdown(v) => v.is_capturing_input(),
            Viewer::Csv(v) => v.is_capturing_input(),
            Viewer::Tree(v) => v.is_capturing_input(),
            Viewer::Image(_) => false,
            Viewer::Text(v) => v.is_capturing_input(),
            Viewer::Hex(v) => v.is_capturing_input(),
            Viewer::Directory(v) => v.is_capturing_input(),
            Viewer::Message(v) => v.is_capturing_input(),
            Viewer::Log(v) => v.is_capturing_input(),
            Viewer::WindowText(v) => v.is_capturing_input(),
            Viewer::Diff(v) => v.is_capturing_input(),
            Viewer::Docs(v) => v.is_capturing_input(),
            Viewer::Archive(v) => v.is_capturing_input(),
            Viewer::Sqlite(v) => v.is_capturing_input(),
            Viewer::Env(v) => v.is_capturing_input(),
        }
    }

    pub fn reload(&mut self, content: &str, base_dir: Option<&Path>) {
        match self {
            Viewer::Markdown(v) => v.reload(content, base_dir),
            Viewer::Csv(v) => v.reload(content),
            Viewer::Tree(v) => v.reload(content),
            Viewer::Image(_) => {}
            Viewer::Text(v) => v.reload(content),
            Viewer::Directory(v) => v.reload(),
            Viewer::Env(v) => v.reload(content),
            Viewer::Diff(v) => v.reload(),
            Viewer::Log(v) => v.reload(),
            _ => {}
        }
    }

    pub fn reload_image_file(&mut self, path: &Path) {
        if let Viewer::Image(v) = self {
            v.reload_from_file(path);
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, theme: &Theme) -> ViewerAction {
        match self {
            Viewer::Markdown(v) => v.handle_key(key, theme),
            Viewer::Csv(v) => v.handle_key(key, theme),
            Viewer::Tree(v) => v.handle_key(key, theme),
            Viewer::Image(v) => v.handle_key(key, theme),
            Viewer::Text(v) => v.handle_key(key, theme),
            Viewer::Hex(v) => v.handle_key(key, theme),
            Viewer::Directory(v) => v.handle_key_host(key, theme),
            Viewer::Message(v) => v.handle_key(key, theme),
            Viewer::Log(v) => v.handle_key(key, theme),
            Viewer::WindowText(v) => v.handle_key(key, theme),
            Viewer::Diff(v) => v.handle_key(key, theme),
            Viewer::Docs(v) => v.handle_key(key, theme),
            Viewer::Archive(v) => v.handle_key(key, theme),
            Viewer::Sqlite(v) => v.handle_key(key, theme),
            Viewer::Env(v) => v.handle_key(key, theme),
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        match self {
            Viewer::Markdown(v) => v.handle_mouse(mouse, area),
            Viewer::Csv(v) => v.handle_mouse(mouse, area),
            Viewer::Tree(v) => v.handle_mouse(mouse, area),
            Viewer::Image(v) => v.handle_mouse(mouse, area),
            Viewer::Text(v) => v.handle_mouse(mouse, area),
            Viewer::Hex(v) => v.handle_mouse(mouse, area),
            Viewer::Directory(v) => v.handle_mouse_host(mouse, area),
            Viewer::Message(v) => v.handle_mouse(mouse, area),
            Viewer::Log(v) => v.handle_mouse(mouse, area),
            Viewer::WindowText(v) => v.handle_mouse(mouse, area),
            Viewer::Diff(v) => v.handle_mouse(mouse, area),
            Viewer::Docs(v) => v.handle_mouse(mouse, area),
            Viewer::Archive(v) => v.handle_mouse(mouse, area),
            Viewer::Sqlite(v) => v.handle_mouse(mouse, area),
            Viewer::Env(v) => v.handle_mouse(mouse, area),
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        match self {
            Viewer::Markdown(v) => v.render(frame, area, theme),
            Viewer::Csv(v) => v.render(frame, area, theme),
            Viewer::Tree(v) => v.render(frame, area, theme),
            Viewer::Image(v) => v.render(frame, area, theme),
            Viewer::Text(v) => v.render(frame, area, theme),
            Viewer::Hex(v) => v.render(frame, area, theme),
            Viewer::Directory(v) => v.render_themed(frame, area, theme),
            Viewer::Message(v) => v.render(frame, area, theme),
            Viewer::Log(v) => v.render(frame, area, theme),
            Viewer::WindowText(v) => v.render(frame, area, theme),
            Viewer::Diff(v) => v.render(frame, area, theme),
            Viewer::Docs(v) => v.render(frame, area, theme),
            Viewer::Archive(v) => v.render(frame, area, theme),
            Viewer::Sqlite(v) => v.render(frame, area, theme),
            Viewer::Env(v) => v.render(frame, area, theme),
        }
    }

    pub fn status_left(&self) -> String {
        match self {
            Viewer::Markdown(v) => v.status_left(),
            Viewer::Csv(v) => v.status_left(),
            Viewer::Tree(v) => v.status_left(),
            Viewer::Image(v) => v.status_left(),
            Viewer::Text(v) => v.status_left(),
            Viewer::Hex(v) => v.status_left(),
            Viewer::Directory(v) => v.status_left(),
            Viewer::Message(v) => v.status_left(),
            Viewer::Log(v) => v.status_left(),
            Viewer::WindowText(v) => v.status_left(),
            Viewer::Diff(v) => v.status_left(),
            Viewer::Docs(v) => v.status_left(),
            Viewer::Archive(v) => v.status_left(),
            Viewer::Sqlite(v) => v.status_left(),
            Viewer::Env(v) => v.status_left(),
        }
    }

    pub fn status_right(&self) -> String {
        match self {
            Viewer::Markdown(v) => v.status_right(),
            Viewer::Csv(v) => v.status_right(),
            Viewer::Tree(v) => v.status_right(),
            Viewer::Image(v) => v.status_right(),
            Viewer::Text(v) => v.status_right(),
            Viewer::Hex(v) => v.status_right(),
            Viewer::Directory(v) => v.status_right(),
            Viewer::Message(v) => v.status_right(),
            Viewer::Log(v) => v.status_right(),
            Viewer::WindowText(v) => v.status_right(),
            Viewer::Diff(v) => v.status_right(),
            Viewer::Docs(v) => v.status_right(),
            Viewer::Archive(v) => v.status_right(),
            Viewer::Sqlite(v) => v.status_right(),
            Viewer::Env(v) => v.status_right(),
        }
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            Viewer::Markdown(v) => v.help_bindings(),
            Viewer::Csv(v) => v.help_bindings(),
            Viewer::Tree(v) => v.help_bindings(),
            Viewer::Image(v) => v.help_bindings(),
            Viewer::Text(v) => v.help_bindings(),
            Viewer::Hex(v) => v.help_bindings(),
            Viewer::Directory(v) => v.help_bindings(),
            Viewer::Message(v) => v.help_bindings(),
            Viewer::Log(v) => v.help_bindings(),
            Viewer::WindowText(v) => v.help_bindings(),
            Viewer::Diff(v) => v.help_bindings(),
            Viewer::Docs(v) => v.help_bindings(),
            Viewer::Archive(v) => v.help_bindings(),
            Viewer::Sqlite(v) => v.help_bindings(),
            Viewer::Env(v) => v.help_bindings(),
        }
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        match self {
            Viewer::Text(v) => v.goto_line(line_1based),
            Viewer::Markdown(v) => v.goto_line(line_1based),
            Viewer::Csv(v) => {
                v.selected_row = line_1based.saturating_sub(1);
            }
            Viewer::Tree(v) => {
                v.selected = line_1based.saturating_sub(1);
            }
            Viewer::Hex(v) => v.goto_line(line_1based),
            Viewer::Directory(v) => v.goto_line(line_1based),
            Viewer::Diff(v) => v.goto_line(line_1based),
            Viewer::Docs(v) => v.goto_line(line_1based),
            Viewer::Archive(v) => v.goto_line(line_1based),
            Viewer::Sqlite(v) => v.goto_line(line_1based),
            Viewer::Env(v) => v.goto_line(line_1based),
            Viewer::Log(v) => v.goto_line(line_1based),
            _ => {}
        }
    }

    pub fn goto_anchor(&mut self, name: &str) {
        match self {
            Viewer::Markdown(v) => {
                let _ = v.goto_anchor(name);
            }
            Viewer::Diff(v) => v.goto_anchor(name),
            Viewer::Docs(v) => v.goto_anchor(name),
            Viewer::Log(v) => v.goto_anchor(name),
            _ => {}
        }
    }

    pub fn tick(&mut self) {
        match self {
            Viewer::Log(v) => v.tick(),
            Viewer::Markdown(v) => v.tick(),
            Viewer::Image(v) => v.tick(),
            Viewer::Directory(v) => v.tick(),
            Viewer::Diff(v) => v.tick(),
            Viewer::Docs(v) => v.tick(),
            _ => {}
        }
    }

    pub fn shutdown(&mut self) {
        match self {
            Viewer::Markdown(v) => v.shutdown(),
            Viewer::Image(v) => v.shutdown(),
            Viewer::Directory(v) => v.shutdown(),
            Viewer::Diff(v) => v.shutdown(),
            Viewer::Docs(v) => v.shutdown(),
            Viewer::Log(v) => v.shutdown(),
            _ => {}
        }
    }

    pub fn set_wrap(&mut self, wrap: bool) {
        if let Viewer::Text(v) = self {
            v.set_wrap(wrap);
        }
    }

    pub fn set_marks(&mut self, marks: Vec<GutterMark>) {
        if let Viewer::Text(v) = self {
            v.set_marks(marks);
        }
    }

    pub fn selection_text(&self) -> Option<String> {
        match self {
            Viewer::Text(v) => v.selection_text(),
            _ => None,
        }
    }
}

pub struct DocumentTab {
    pub title: String,
    pub path: Option<PathBuf>,
    pub format: Format,
    pub viewer: Viewer,
    pub raw_content: Option<String>,
    pub editor: Option<InlineEditor>,
}

impl DocumentTab {
    pub fn from_file(
        path: PathBuf,
        format_override: Option<Format>,
        picker: Picker,
        full_width: bool,
    ) -> anyhow::Result<Self> {
        Self::from_file_with_limits(
            path,
            format_override,
            picker,
            full_width,
            &Limits::default(),
        )
    }

    pub fn from_file_with_limits(
        path: PathBuf,
        format_override: Option<Format>,
        picker: Picker,
        full_width: bool,
        limits: &Limits,
    ) -> anyhow::Result<Self> {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| path.display().to_string());

        if path.is_dir() {
            return Ok(Self {
                title,
                path: Some(path.clone()),
                format: Format::Directory,
                viewer: Viewer::Directory(Box::new(NavViewer::new(&path))),
                raw_content: None,
                editor: None,
            });
        }

        let prefix = read_prefix(&path, 8192).unwrap_or_default();
        let detected = format_override.unwrap_or_else(|| Format::detect_open(Some(&path), &prefix));

        if matches!(
            detected,
            Format::Image | Format::Svg | Format::Audio | Format::Video
        ) || format_override == Some(Format::Image)
        {
            let format = if format_override == Some(Format::Image) {
                Format::Image
            } else {
                detected
            };
            let viewer = Viewer::Image(Box::new(ImageViewer::from_file(&path, picker)));
            return Ok(Self {
                title,
                path: Some(path),
                format,
                viewer,
                raw_content: None,
                editor: None,
            });
        }

        if matches!(
            detected,
            Format::Pdf | Format::Docx | Format::Xlsx | Format::Ods | Format::Ipynb
        ) {
            let kind = DocsKind::from_format(detected).unwrap_or(DocsKind::Pdf);
            return Ok(Self {
                title,
                path: Some(path.clone()),
                format: detected,
                viewer: Viewer::Docs(Box::new(DocsViewer::from_path(&path, kind, picker))),
                raw_content: None,
                editor: None,
            });
        }

        if detected == Format::Archive {
            return Ok(Self {
                title,
                path: Some(path.clone()),
                format: Format::Archive,
                viewer: Viewer::Archive(Box::new(ArchiveViewer::open(path))),
                raw_content: None,
                editor: None,
            });
        }

        if detected == Format::Sqlite {
            return Ok(Self {
                title,
                path: Some(path.clone()),
                format: Format::Sqlite,
                viewer: Viewer::Sqlite(Box::new(SqliteViewer::open(path))),
                raw_content: None,
                editor: None,
            });
        }

        if format_override == Some(Format::Log) {
            return Ok(Self::from_log_file(path, limits));
        }

        let meta_len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if format_override == Some(Format::Hex)
            || detected == Format::Hex
            || (format_override.is_none()
                && meta_len > limits.large_file_bytes
                && looks_binary_file(&path))
        {
            return Ok(Self {
                title,
                path: Some(path.clone()),
                format: Format::Hex,
                viewer: Viewer::Hex(Box::new(HexViewer::from_path(path))),
                raw_content: None,
                editor: None,
            });
        }

        if format_override.is_none() && meta_len > limits.large_file_bytes {
            return Ok(Self {
                title,
                path: Some(path.clone()),
                format: Format::Text,
                viewer: Viewer::WindowText(Box::new(WindowTextViewer::open(&path, limits))),
                raw_content: None,
                editor: None,
            });
        }

        let bytes = std::fs::read(&path)?;
        if format_override.is_none() {
            let sniffed = Format::detect_open(Some(&path), &bytes);
            if matches!(
                sniffed,
                Format::Image
                    | Format::Svg
                    | Format::Audio
                    | Format::Video
                    | Format::Pdf
                    | Format::Docx
                    | Format::Xlsx
                    | Format::Ods
                    | Format::Ipynb
                    | Format::Archive
                    | Format::Sqlite
                    | Format::Hex
            ) {
                return Self::from_bytes_tab(
                    title,
                    Some(path.clone()),
                    &bytes,
                    sniffed,
                    path.parent(),
                    picker,
                    full_width,
                );
            }
        }

        match String::from_utf8(bytes) {
            Ok(content) => {
                let format = format_override.unwrap_or_else(|| {
                    let open = Format::detect_open(Some(&path), content.as_bytes());
                    if matches!(open, Format::Env | Format::Svg) {
                        open
                    } else {
                        Format::detect(Some(&path), &content)
                    }
                });
                let format = if format_override.is_none()
                    && Format::kind_from_path(&path) == Some(Format::Env)
                {
                    Format::Env
                } else {
                    format
                };
                let base_dir = path.parent().map(Path::to_path_buf);
                let viewer = Viewer::from_content_with_path(
                    &content,
                    format,
                    Some(&path),
                    base_dir.as_deref(),
                    picker,
                    full_width,
                );
                Ok(Self {
                    title,
                    path: Some(path),
                    format,
                    viewer,
                    raw_content: Some(content),
                    editor: None,
                })
            }
            Err(err) => {
                if format_override == Some(Format::Image) {
                    anyhow::bail!("File is not valid UTF-8 text (use -f image for images)");
                }
                let bytes = err.into_bytes();
                Ok(Self {
                    title,
                    path: Some(path.clone()),
                    format: Format::Hex,
                    viewer: Viewer::Hex(Box::new(HexViewer::from_bytes(bytes))),
                    raw_content: None,
                    editor: None,
                })
            }
        }
    }

    fn from_bytes_tab(
        title: String,
        path: Option<PathBuf>,
        bytes: &[u8],
        format: Format,
        base_dir: Option<&Path>,
        picker: Picker,
        full_width: bool,
    ) -> anyhow::Result<Self> {
        // A sniff sample may end mid-character, but a complete payload that is
        // not valid UTF-8 still opens as hex.
        let format = if !format.is_binary_like()
            && format != Format::Archive
            && format != Format::Log
            && std::str::from_utf8(bytes).is_err()
        {
            Format::Hex
        } else {
            format
        };
        let viewer = Viewer::from_bytes(
            bytes,
            format,
            &title,
            path.as_deref(),
            base_dir,
            picker,
            full_width,
        );
        let raw_content = if format.is_binary_like() || format == Format::Archive {
            None
        } else {
            String::from_utf8(bytes.to_vec()).ok()
        };
        Ok(Self {
            title,
            path,
            format,
            viewer,
            raw_content,
            editor: None,
        })
    }

    pub fn from_follow_file(path: PathBuf, limits: &Limits) -> Self {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("follow")
            .to_string();
        Self {
            title,
            path: Some(path.clone()),
            format: Format::Log,
            viewer: Viewer::Log(Box::new(LogViewer::from_follow_file(&path, limits))),
            raw_content: None,
            editor: None,
        }
    }

    pub fn from_log_file(path: PathBuf, limits: &Limits) -> Self {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("log")
            .to_string();
        Self {
            title,
            path: Some(path.clone()),
            format: Format::Log,
            viewer: Viewer::Log(Box::new(LogViewer::from_log_file(&path, limits))),
            raw_content: None,
            editor: None,
        }
    }

    pub fn from_log_bytes(title: &str, bytes: &[u8], limits: &Limits) -> Self {
        Self {
            title: title.to_string(),
            path: None,
            format: Format::Log,
            viewer: Viewer::Log(Box::new(LogViewer::from_bytes(title, bytes, limits))),
            raw_content: None,
            editor: None,
        }
    }

    pub fn from_stdin_follow(pump: StdinPump, limits: &Limits) -> Self {
        Self {
            title: "<stdin>".into(),
            path: None,
            format: Format::Log,
            viewer: Viewer::Log(Box::new(LogViewer::from_pump(pump, limits))),
            raw_content: None,
            editor: None,
        }
    }

    pub fn from_diff(old: PathBuf, new: PathBuf, limits: &Limits) -> Self {
        Self {
            title: format!("{} ↔ {}", old.display(), new.display()),
            path: None,
            format: Format::Diff,
            viewer: Viewer::Diff(Box::new(DiffViewer::from_paths(&old, &new, limits))),
            raw_content: None,
            editor: None,
        }
    }

    pub fn from_git(cwd: PathBuf) -> Self {
        Self {
            title: "git status".into(),
            path: None,
            format: Format::Git,
            viewer: Viewer::Diff(Box::new(DiffViewer::open(DiffRequest::Git { cwd }))),
            raw_content: None,
            editor: None,
        }
    }

    pub fn from_blame(path: PathBuf) -> Self {
        let title = format!("blame {}", path.display());
        Self {
            title,
            path: Some(path.clone()),
            format: Format::Blame,
            viewer: Viewer::Diff(Box::new(DiffViewer::open(DiffRequest::Blame { path }))),
            raw_content: None,
            editor: None,
        }
    }

    pub fn from_history(path: PathBuf, commit: Option<String>) -> Self {
        let title = format!("history {}", path.display());
        Self {
            title,
            path: Some(path.clone()),
            format: Format::History,
            viewer: Viewer::Diff(Box::new(DiffViewer::open(DiffRequest::History {
                path,
                commit,
            }))),
            raw_content: None,
            editor: None,
        }
    }

    pub fn from_nested(
        archive: PathBuf,
        inner: &str,
        picker: Picker,
        full_width: bool,
    ) -> Result<Self, String> {
        let inner = crate::open::normalize_archive_inner(inner)?;
        let magic = read_prefix(&archive, 512).unwrap_or_default();
        let kind = crate::data::archive::archive_kind(&archive, &magic)
            .unwrap_or(crate::data::ArchiveKind::Zip);
        let bytes = crate::data::extract_member(&archive, kind, &inner)?;
        let title = format!("{}:{inner}", archive.display());
        let inner_path = PathBuf::from(&inner);
        let format = Format::detect_open(Some(&inner_path), &bytes);
        Self::from_bytes_tab(
            title,
            None,
            &bytes,
            format,
            archive.parent(),
            picker,
            full_width,
        )
        .map_err(|e| e.to_string())
    }

    pub fn from_memory(
        title: String,
        content: &str,
        format_override: Option<Format>,
        base_dir: Option<&Path>,
        picker: Picker,
        full_width: bool,
    ) -> Self {
        let format = format_override.unwrap_or_else(|| Format::detect(None, content));
        let viewer =
            Viewer::from_content_with_path(content, format, None, base_dir, picker, full_width);
        Self {
            title,
            path: None,
            format,
            viewer,
            raw_content: Some(content.to_string()),
            editor: None,
        }
    }

    pub fn from_stdin_bytes(
        bytes: &[u8],
        format_override: Option<Format>,
        base_dir: Option<&Path>,
        picker: Picker,
        full_width: bool,
    ) -> anyhow::Result<Self> {
        if format_override == Some(Format::Image)
            || (format_override.is_none() && Format::is_image_bytes(bytes))
        {
            return Ok(Self {
                title: "<stdin>".to_string(),
                path: None,
                format: Format::Image,
                viewer: Viewer::Image(Box::new(ImageViewer::from_bytes(bytes, picker))),
                raw_content: None,
                editor: None,
            });
        }

        let detected = format_override.unwrap_or_else(|| Format::detect_open(None, bytes));
        if detected == Format::Log {
            return Ok(Self::from_log_bytes("<stdin>", bytes, &Limits::default()));
        }
        if matches!(
            detected,
            Format::Svg
                | Format::Audio
                | Format::Video
                | Format::Pdf
                | Format::Docx
                | Format::Xlsx
                | Format::Ods
                | Format::Ipynb
                | Format::Archive
                | Format::Sqlite
                | Format::Hex
        ) {
            return Self::from_bytes_tab(
                "<stdin>".into(),
                None,
                bytes,
                detected,
                base_dir,
                picker,
                full_width,
            );
        }

        match String::from_utf8(bytes.to_vec()) {
            Ok(content) => {
                let format = format_override.unwrap_or_else(|| {
                    if detected == Format::Env {
                        Format::Env
                    } else {
                        Format::detect(None, &content)
                    }
                });
                Ok(Self::from_memory(
                    "<stdin>".to_string(),
                    &content,
                    Some(format),
                    base_dir,
                    picker,
                    full_width,
                ))
            }
            Err(err) => {
                if format_override == Some(Format::Image) {
                    anyhow::bail!("Stdin is not valid UTF-8 text");
                }
                Ok(Self {
                    title: "<stdin>".into(),
                    path: None,
                    format: Format::Hex,
                    viewer: Viewer::Hex(Box::new(HexViewer::from_bytes(err.into_bytes()))),
                    raw_content: None,
                    editor: None,
                })
            }
        }
    }

    pub fn badge(&self) -> String {
        if self.editor.is_some() {
            "EDIT".to_string()
        } else {
            self.viewer.display_badge(self.format)
        }
    }

    pub fn is_editing(&self) -> bool {
        self.editor.is_some()
    }

    pub fn is_dirty(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.dirty)
    }

    pub fn enter_edit_mode(&mut self) -> Result<(), String> {
        if self.viewer.is_image() || self.format.is_binary_like() {
            return Err("Binary files cannot be edited as text".to_string());
        }
        if matches!(
            self.format,
            Format::Archive | Format::Sqlite | Format::Directory | Format::Diff | Format::Git
        ) {
            return Err("This view has no in-memory text to edit".to_string());
        }
        if self.raw_content.is_none() {
            return Err("This view has no in-memory text to edit".to_string());
        }
        let content = self.raw_content.clone().unwrap_or_default();
        let lang = self.viewer.syntax_lang(self.format);
        let line = self.viewer.current_line();
        self.editor = Some(InlineEditor::new(&content, &lang, line));
        Ok(())
    }

    pub fn apply_saved_text(&mut self, content: String) -> Result<String, String> {
        let msg = if let Some(path) = &self.path {
            atomic_save_text(path, &content, self.raw_content.as_deref())?;
            format!("[saved {}]", self.title)
        } else {
            "[updated in memory (stdin)]".to_string()
        };
        let base_dir = self.path.as_deref().and_then(Path::parent);
        self.viewer.reload(&content, base_dir);
        self.raw_content = Some(content);
        if let Some(ed) = self.editor.as_mut() {
            ed.mark_saved();
        }
        Ok(msg)
    }

    pub fn sync_markdown_source(&mut self) {
        if let Some(src) = self.viewer.markdown_source() {
            self.raw_content = Some(src.to_string());
        }
    }

    pub fn reload_from_disk(&mut self) -> bool {
        let Some(path) = self.path.clone() else {
            return false;
        };
        if self.viewer.is_image() {
            self.viewer.reload_image_file(&path);
            return true;
        }
        if matches!(self.viewer, Viewer::Directory(_)) {
            self.viewer.reload("", None);
            return true;
        }
        if let Viewer::Docs(v) = &mut self.viewer {
            v.reload_from_path(&path);
            return true;
        }
        if matches!(
            self.viewer,
            Viewer::Log(_)
                | Viewer::Hex(_)
                | Viewer::WindowText(_)
                | Viewer::Diff(_)
                | Viewer::Archive(_)
                | Viewer::Sqlite(_)
        ) {
            if let Viewer::Diff(v) = &mut self.viewer {
                v.reload();
            } else if let Viewer::Log(v) = &mut self.viewer {
                v.reload();
            } else {
                self.viewer.tick();
            }
            return true;
        }
        if self.is_dirty() {
            return false;
        }
        if let Ok(content) = std::fs::read_to_string(&path) {
            let base_dir = path.parent().map(Path::to_path_buf);
            self.viewer.reload(&content, base_dir.as_deref());
            self.raw_content = Some(content);
            return true;
        }
        false
    }
}

impl Drop for DocumentTab {
    fn drop(&mut self) {
        self.viewer.shutdown();
    }
}

/// Write editor contents without truncating the original file on crash.
/// Refuses symlinks and refuses to overwrite a file that changed on disk.
fn atomic_save_text(path: &Path, content: &str, expected: Option<&str>) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("Save failed: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("Save failed: refusing to write through a symlink".to_string());
    }
    if !meta.is_file() {
        return Err("Save failed: target is not a regular file".to_string());
    }
    if let Some(expected) = expected {
        let current = fs::read_to_string(path).map_err(|e| format!("Save failed: {e}"))?;
        if current != expected {
            return Err("Save failed: file changed on disk".to_string());
        }
    }

    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(
        ".peek-save-{}-{}-{}",
        std::process::id(),
        nanos,
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
    ));
    let write_res = (|| -> Result<(), String> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            opts.mode(meta.permissions().mode());
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|e| format!("Save failed: temp create: {e}"))?;
        file.write_all(content.as_bytes())
            .map_err(|e| format!("Save failed: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("Save failed: fsync: {e}"))?;
        let again = fs::symlink_metadata(path).map_err(|e| format!("Save failed: {e}"))?;
        if again.file_type().is_symlink() {
            return Err("Save failed: refusing to write through a symlink".to_string());
        }
        if let Some(expected) = expected {
            let current = fs::read_to_string(path).map_err(|e| format!("Save failed: {e}"))?;
            if current != expected {
                return Err("Save failed: file changed on disk".to_string());
            }
        }
        fs::rename(&tmp, path).map_err(|e| format!("Save failed: rename: {e}"))?;
        let _ = fs::set_permissions(path, meta.permissions());
        if let Ok(dir_file) = fs::File::open(dir) {
            let _ = dir_file.sync_all();
        }
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

fn looks_binary_file(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 512];
    let n = f.read(&mut buf).unwrap_or(0);
    buf[..n].contains(&0)
}

fn read_prefix(path: &Path, n: usize) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; n];
    let got = f.read(&mut buf)?;
    buf.truncate(got);
    Ok(buf)
}

fn materialize_temp(bytes: &[u8], suffix: &str) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join("peek-open");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = format!(
        "peek-{}-{}.{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
        suffix
    );
    let path = dir.join(name);
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(path)
}
