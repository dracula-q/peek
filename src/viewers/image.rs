use std::io::Cursor;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use image::{DynamicImage, ImageFormat};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect, Size};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui_image::Resize;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::sliced::{SignedPosition, SlicedImage, SlicedProtocol};

use crate::theme::Theme;
use crate::viewers::ViewerAction;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ZoomMode {
    Fit,
    Scale(f32),
}

pub struct ImageViewer {
    path: Option<PathBuf>,
    picker: Picker,
    image: Option<DynamicImage>,
    error: Option<String>,
    pixel_width: u32,
    pixel_height: u32,
    file_size: u64,
    format_name: String,
    color_type: String,
    pub zoom: ZoomMode,
    pub pan_x: i16,
    pub pan_y: i16,
    pub show_info: bool,
    cached_proto: Option<(Size, SlicedProtocol)>,
}

impl ImageViewer {
    pub fn from_file(path: &Path, picker: Picker) -> Self {
        let mut viewer = Self {
            path: Some(path.to_path_buf()),
            picker,
            image: None,
            error: None,
            pixel_width: 0,
            pixel_height: 0,
            file_size: 0,
            format_name: "IMAGE".to_string(),
            color_type: String::new(),
            zoom: ZoomMode::Fit,
            pan_x: 0,
            pan_y: 0,
            show_info: true,
            cached_proto: None,
        };
        viewer.load_from_file(path);
        viewer
    }

    pub fn from_bytes(bytes: &[u8], picker: Picker) -> Self {
        let mut viewer = Self {
            path: None,
            picker,
            image: None,
            error: None,
            pixel_width: 0,
            pixel_height: 0,
            file_size: bytes.len() as u64,
            format_name: "IMAGE".to_string(),
            color_type: String::new(),
            zoom: ZoomMode::Fit,
            pan_x: 0,
            pan_y: 0,
            show_info: true,
            cached_proto: None,
        };
        viewer.load_from_bytes(bytes);
        viewer
    }

    pub fn reload_from_file(&mut self, path: &Path) {
        self.path = Some(path.to_path_buf());
        self.load_from_file(path);
    }

    fn load_from_file(&mut self, path: &Path) {
        self.cached_proto = None;
        self.file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        match std::fs::read(path) {
            Ok(bytes) => self.load_from_bytes(&bytes),
            Err(err) => {
                self.image = None;
                self.error = Some(format!("Failed to read image: {err}"));
            }
        }
    }

    fn load_from_bytes(&mut self, bytes: &[u8]) {
        self.cached_proto = None;
        self.file_size = bytes.len() as u64;
        let reader = match image::ImageReader::new(Cursor::new(bytes)).with_guessed_format() {
            Ok(r) => r,
            Err(err) => {
                self.image = None;
                self.error = Some(format!("Unrecognized image format: {err}"));
                return;
            }
        };
        self.format_name = reader
            .format()
            .map(format_name)
            .unwrap_or("IMAGE")
            .to_string();

        match reader.decode() {
            Ok(dyn_img) => {
                self.pixel_width = dyn_img.width();
                self.pixel_height = dyn_img.height();
                self.color_type = format!("{:?}", dyn_img.color());
                self.image = Some(dyn_img);
                self.error = None;
            }
            Err(err) => {
                self.image = None;
                self.error = Some(format!("Failed to decode image: {err}"));
            }
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.image.is_some()
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.pixel_width, self.pixel_height)
    }

    pub fn format_label(&self) -> &str {
        &self.format_name
    }

    pub fn protocol_label(&self) -> &'static str {
        match self.picker.protocol_type() {
            ProtocolType::Kitty => "Kitty Graphics",
            ProtocolType::Sixel => "Sixel",
            ProtocolType::Iterm2 => "iTerm2",
            ProtocolType::Halfblocks => "Halfblocks",
        }
    }

    fn target_cell_size(&self, area: Rect) -> Size {
        let Some(_) = &self.image else {
            return Size::new(area.width.max(1), area.height.max(1));
        };
        let fs = self.picker.font_size();
        let fw = f64::from(fs.width.max(1));
        let fh = f64::from(fs.height.max(1));
        let nat_cols = (f64::from(self.pixel_width) / fw).ceil().max(2.0);
        let nat_rows = (f64::from(self.pixel_height) / fh).ceil().max(2.0);

        match self.zoom {
            ZoomMode::Fit => Size::new(area.width.max(2), area.height.max(2)),
            ZoomMode::Scale(factor) => {
                let cols = (nat_cols * f64::from(factor)).round().clamp(2.0, 2000.0) as u16;
                let rows = (nat_rows * f64::from(factor)).round().clamp(2.0, 2000.0) as u16;
                Size::new(cols, rows)
            }
        }
    }

    fn ensure_protocol(&mut self, target: Size) -> Option<&SlicedProtocol> {
        let image = self.image.as_ref()?;
        let needs_rebuild = match &self.cached_proto {
            Some((sz, _)) => *sz != target,
            None => true,
        };
        if needs_rebuild
            && let Ok(proto) = SlicedProtocol::new_with_resize(
                &self.picker,
                image.clone(),
                target,
                Resize::Fit(None),
            )
        {
            self.cached_proto = Some((target, proto));
        }
        self.cached_proto.as_ref().map(|(_, p)| p)
    }

    fn current_scale_factor(&self) -> f32 {
        match self.zoom {
            ZoomMode::Fit => 1.0,
            ZoomMode::Scale(f) => f,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        match (key.code, key.modifiers) {
            (KeyCode::Char('z') | KeyCode::Enter, KeyModifiers::NONE) => {
                self.zoom = match self.zoom {
                    ZoomMode::Fit => ZoomMode::Scale(1.0),
                    ZoomMode::Scale(_) => ZoomMode::Fit,
                };
                self.pan_x = 0;
                self.pan_y = 0;
                return ViewerAction::Status(match self.zoom {
                    ZoomMode::Fit => "Zoom: Fit to window".to_string(),
                    ZoomMode::Scale(s) => format!("Zoom: {:.0}% (1:1 pixels)", s * 100.0),
                });
            }
            (KeyCode::Char('+' | '='), _) => {
                let next = (self.current_scale_factor() + 0.25).min(4.0);
                self.zoom = ZoomMode::Scale(next);
                return ViewerAction::Status(format!("Zoom: {:.0}%", next * 100.0));
            }
            (KeyCode::Char('-'), _) => {
                let next = (self.current_scale_factor() - 0.25).max(0.25);
                self.zoom = ZoomMode::Scale(next);
                return ViewerAction::Status(format!("Zoom: {:.0}%", next * 100.0));
            }
            (KeyCode::Char('0'), KeyModifiers::NONE) => {
                self.zoom = ZoomMode::Fit;
                self.pan_x = 0;
                self.pan_y = 0;
                return ViewerAction::Status("Zoom: Fit to window".to_string());
            }
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => {
                self.pan_y = self.pan_y.saturating_sub(2);
            }
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => {
                self.pan_y = self.pan_y.saturating_add(2);
            }
            (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE) => {
                self.pan_x = self.pan_x.saturating_sub(4);
            }
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                self.pan_x = self.pan_x.saturating_add(4);
            }
            (KeyCode::Char('i'), KeyModifiers::NONE) => {
                self.show_info = !self.show_info;
            }
            (KeyCode::Char('p' | 'y'), KeyModifiers::NONE) => {
                let text = self
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| {
                        format!(
                            "{} {}x{}px ({})",
                            self.format_name, self.pixel_width, self.pixel_height, self.color_type
                        )
                    });
                return ViewerAction::Copy {
                    label: "image path".to_string(),
                    text,
                };
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, _area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                let next = (self.current_scale_factor() + 0.25).min(4.0);
                self.zoom = ZoomMode::Scale(next);
            }
            MouseEventKind::ScrollDown => {
                let next = (self.current_scale_factor() - 0.25).max(0.25);
                self.zoom = ZoomMode::Scale(next);
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if area.height == 0 || area.width == 0 {
            return;
        }

        let (img_area, info_area) = if self.show_info && area.height >= 3 {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(2), Constraint::Length(1)])
                .split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };

        if let Some(err) = &self.error {
            let msg = Paragraph::new(format!("\n  ✖ {err}"))
                .style(Style::default().fg(theme.error).bg(theme.bg))
                .wrap(Wrap { trim: false });
            frame.render_widget(msg, img_area);
        } else {
            let target = self.target_cell_size(img_area);
            let pan_x = self.pan_x;
            let pan_y = self.pan_y;
            let is_fit = matches!(self.zoom, ZoomMode::Fit);

            if let Some(proto) = self.ensure_protocol(target) {
                let psize = proto.size();
                let (ox, oy) = if is_fit {
                    let cx = img_area.width.saturating_sub(psize.width) / 2;
                    let cy = img_area.height.saturating_sub(psize.height) / 2;
                    (cx.min(i16::MAX as u16) as i16, cy.min(i16::MAX as u16) as i16)
                } else {
                    let base_x = (i32::from(img_area.width) - i32::from(psize.width)) / 2;
                    let base_y = (i32::from(img_area.height) - i32::from(psize.height)) / 2;
                    (
                        (base_x + i32::from(pan_x)).clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                            as i16,
                        (base_y + i32::from(pan_y)).clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                            as i16,
                    )
                };
                frame.render_widget(
                    SlicedImage::new(proto, SignedPosition::from((ox, oy))),
                    img_area,
                );
            }
        }

        if let Some(ia) = info_area {
            let zoom_str = match self.zoom {
                ZoomMode::Fit => "Fit".to_string(),
                ZoomMode::Scale(s) => format!("{:.0}%", s * 100.0),
            };
            let aspect = if self.pixel_height > 0 {
                format!("{:.2}:1", f64::from(self.pixel_width) / f64::from(self.pixel_height))
            } else {
                "-".to_string()
            };
            let path_display = self
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<stdin>".to_string());
            let info_line = Line::from(vec![
                Span::styled(
                    format!(" {} ", self.format_name),
                    Style::default()
                        .fg(theme.selection_fg)
                        .bg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        " {}×{}px ({aspect}) • {} • {} • Zoom: {zoom_str} • {} • {path_display}",
                        self.pixel_width,
                        self.pixel_height,
                        self.color_type,
                        human_size(self.file_size),
                        self.protocol_label(),
                    ),
                    Style::default().fg(theme.fg).bg(theme.surface_alt),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(info_line).style(Style::default().bg(theme.surface_alt)),
                ia,
            );
        }
    }

    pub fn status_left(&self) -> String {
        if self.error.is_some() {
            "Image decode error".to_string()
        } else {
            format!(
                "{} • {}×{}px • {}",
                self.format_name,
                self.pixel_width,
                self.pixel_height,
                human_size(self.file_size)
            )
        }
    }

    pub fn status_right(&self) -> String {
        let zoom = match self.zoom {
            ZoomMode::Fit => "Fit".to_string(),
            ZoomMode::Scale(s) => format!("{:.0}%", s * 100.0),
        };
        format!("{zoom} • {}", self.protocol_label())
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("z / Enter", "Toggle Fit-to-window / 1:1 pixel scale"),
            ("+ / - / 0", "Zoom in / zoom out / reset to Fit"),
            ("h / j / k / l", "Pan image when zoomed"),
            ("i", "Toggle image metadata bar"),
            ("p / y", "Copy image path"),
            ("Mouse wheel", "Zoom in / out"),
        ]
    }
}

fn format_name(fmt: ImageFormat) -> &'static str {
    match fmt {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Gif => "GIF",
        ImageFormat::WebP => "WEBP",
        ImageFormat::Bmp => "BMP",
        ImageFormat::Ico => "ICO",
        ImageFormat::Tiff => "TIFF",
        _ => "IMAGE",
    }
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
