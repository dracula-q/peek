pub mod csv;
pub mod editor;
pub mod image;
pub mod markdown;
pub mod text;
pub mod tree;

use std::path::{Path, PathBuf};

use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui_image::picker::Picker;

use crate::format::Format;
use crate::highlight::detect_code_language;
use crate::theme::Theme;

use self::csv::CsvViewer;
use self::editor::InlineEditor;
use self::image::ImageViewer;
use self::markdown::MarkdownViewer;
use self::text::TextViewer;
use self::tree::TreeViewer;

#[derive(Debug, Clone)]
pub enum ViewerAction {
    None,
    Copy { label: String, text: String },
    Status(String),
}

pub enum Viewer {
    Markdown(Box<MarkdownViewer>),
    Csv(Box<CsvViewer>),
    Tree(Box<TreeViewer>),
    Image(Box<ImageViewer>),
    Text(Box<TextViewer>),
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
            Format::Markdown => Viewer::Markdown(Box::new(MarkdownViewer::new(
                content,
                base_dir,
                picker,
                full_width,
            ))),
            Format::Csv => Viewer::Csv(Box::new(CsvViewer::new(content, false))),
            Format::Tsv => Viewer::Csv(Box::new(CsvViewer::new(content, true))),
            Format::Json | Format::Jsonl | Format::Yaml | Format::Toml => {
                Viewer::Tree(Box::new(TreeViewer::new(content, format)))
            }
            Format::Image => Viewer::Image(Box::new(ImageViewer::from_bytes(
                content.as_bytes(),
                picker,
            ))),
            Format::Text => {
                let (lang, badge) = detect_code_language(path, content);
                Viewer::Text(Box::new(TextViewer::new_with_badge(content, &lang, &badge)))
            }
        }
    }

    pub fn is_tree(&self) -> bool {
        matches!(self, Viewer::Tree(_))
    }

    pub fn is_image(&self) -> bool {
        matches!(self, Viewer::Image(_))
    }

    pub fn current_line(&self) -> usize {
        match self {
            Viewer::Markdown(v) => v.scroll_y + 1,
            Viewer::Csv(v) => v.current_line(),
            Viewer::Tree(v) => v.current_line(),
            Viewer::Image(_) => 1,
            Viewer::Text(v) => v.cursor_line + 1,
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
        }
    }

    pub fn reload(&mut self, content: &str, base_dir: Option<&Path>) {
        match self {
            Viewer::Markdown(v) => v.reload(content, base_dir),
            Viewer::Csv(v) => v.reload(content),
            Viewer::Tree(v) => v.reload(content),
            Viewer::Image(_) => {}
            Viewer::Text(v) => v.reload(content),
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
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        match self {
            Viewer::Markdown(v) => v.handle_mouse(mouse, area),
            Viewer::Csv(v) => v.handle_mouse(mouse, area),
            Viewer::Tree(v) => v.handle_mouse(mouse, area),
            Viewer::Image(v) => v.handle_mouse(mouse, area),
            Viewer::Text(v) => v.handle_mouse(mouse, area),
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        match self {
            Viewer::Markdown(v) => v.render(frame, area, theme),
            Viewer::Csv(v) => v.render(frame, area, theme),
            Viewer::Tree(v) => v.render(frame, area, theme),
            Viewer::Image(v) => v.render(frame, area, theme),
            Viewer::Text(v) => v.render(frame, area, theme),
        }
    }

    pub fn status_left(&self) -> String {
        match self {
            Viewer::Markdown(v) => v.status_left(),
            Viewer::Csv(v) => v.status_left(),
            Viewer::Tree(v) => v.status_left(),
            Viewer::Image(v) => v.status_left(),
            Viewer::Text(v) => v.status_left(),
        }
    }

    pub fn status_right(&self) -> String {
        match self {
            Viewer::Markdown(v) => v.status_right(),
            Viewer::Csv(v) => v.status_right(),
            Viewer::Tree(v) => v.status_right(),
            Viewer::Image(v) => v.status_right(),
            Viewer::Text(v) => v.status_right(),
        }
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            Viewer::Markdown(v) => v.help_bindings(),
            Viewer::Csv(v) => v.help_bindings(),
            Viewer::Tree(v) => v.help_bindings(),
            Viewer::Image(v) => v.help_bindings(),
            Viewer::Text(v) => v.help_bindings(),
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
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| path.display().to_string());

        let is_img = format_override == Some(Format::Image)
            || (format_override.is_none() && Format::is_image_path(&path));

        if is_img {
            let viewer = Viewer::Image(Box::new(ImageViewer::from_file(&path, picker)));
            return Ok(Self {
                title,
                path: Some(path),
                format: Format::Image,
                viewer,
                raw_content: None,
                editor: None,
            });
        }

        let bytes = std::fs::read(&path)?;
        if format_override.is_none() && Format::is_image_bytes(&bytes) {
            let viewer = Viewer::Image(Box::new(ImageViewer::from_file(&path, picker)));
            return Ok(Self {
                title,
                path: Some(path),
                format: Format::Image,
                viewer,
                raw_content: None,
                editor: None,
            });
        }

        let content = String::from_utf8(bytes)
            .map_err(|_| anyhow::anyhow!("File is not valid UTF-8 text (use -f image for images)"))?;
        let format = format_override.unwrap_or_else(|| Format::detect(Some(&path), &content));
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

        let content = String::from_utf8(bytes.to_vec())
            .map_err(|_| anyhow::anyhow!("Stdin is not valid UTF-8 text"))?;
        Ok(Self::from_memory(
            "<stdin>".to_string(),
            &content,
            format_override,
            base_dir,
            picker,
            full_width,
        ))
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
        if self.viewer.is_image() {
            return Err("Binary images cannot be edited as text".to_string());
        }
        let content = self.raw_content.clone().unwrap_or_default();
        let lang = self.viewer.syntax_lang(self.format);
        let line = self.viewer.current_line();
        self.editor = Some(InlineEditor::new(&content, &lang, line));
        Ok(())
    }

    pub fn apply_saved_text(&mut self, content: String) -> Result<String, String> {
        let msg = if let Some(path) = &self.path {
            std::fs::write(path, &content).map_err(|e| format!("Save failed: {e}"))?;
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

    pub fn reload_from_disk(&mut self) -> bool {
        let Some(path) = self.path.clone() else {
            return false;
        };
        if self.viewer.is_image() {
            self.viewer.reload_image_file(&path);
            return true;
        }
        // Do not clobber active unsaved inline edits when disk watcher fires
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
