use std::path::Path;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui_image::picker::Picker;

use crate::theme::Theme;

use super::MarkdownViewer;

/// Live Markdown preview widget for the editor split slot.
/// Core owns the split; the integrator feeds editor text into `set_content`.
pub struct MarkdownPreview {
    viewer: MarkdownViewer,
}

impl MarkdownPreview {
    pub fn new(content: &str, base_dir: Option<&Path>, picker: Picker) -> Self {
        let mut viewer = MarkdownViewer::new(content, base_dir, picker, true);
        viewer.show_toc = false;
        viewer.set_preview_mode(true);
        Self { viewer }
    }

    pub fn set_content(&mut self, content: &str, base_dir: Option<&Path>) {
        self.viewer.reload(content, base_dir);
        self.viewer.show_toc = false;
    }

    pub fn set_source_path(&mut self, path: impl AsRef<Path>) {
        self.viewer.set_source_path(path.as_ref().to_path_buf());
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        self.viewer.render(frame, area, theme);
    }

    pub fn viewer(&self) -> &MarkdownViewer {
        &self.viewer
    }

    pub fn viewer_mut(&mut self) -> &mut MarkdownViewer {
        &mut self.viewer
    }
}
