use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use image::{DynamicImage, ImageFormat, Limits};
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

pub use crate::media;

use crate::media::audio::{AudioInfo, probe_audio_bytes, probe_audio_path};
use crate::media::gif::{GifAnimation, decode_gif};
use crate::media::limits::{
    MAX_DECODE_ALLOC, MAX_IMAGE_BYTES, MAX_RASTER_DIM, MAX_STDIN_MEDIA_BYTES,
};
use crate::media::playback::Playback;
use crate::media::sniff::{MediaKind, kind_from_path, looks_like_svg, sniff_media_bytes};
use crate::media::svg::render_svg;
use crate::media::tools::TempMediaFile;
use crate::media::video::{VideoPreview, probe_and_preview};

pub use crate::media::{
    CommandSpec, MediaKind as ImageMediaKind, commands as media_commands, is_extended_media_path,
    is_media_path, kind_from_path as media_kind_from_path,
    sniff_media_bytes as sniff_image_media_bytes,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ZoomMode {
    Fit,
    Scale(f32),
}

struct GifPlayback {
    anim: GifAnimation,
    index: usize,
    playing: bool,
    last_switch: Instant,
}

struct AudioPlayback {
    info: AudioInfo,
    player: Option<Playback>,
    temp: Option<TempMediaFile>,
    playing: bool,
    message: Option<String>,
}

struct VideoPlayback {
    preview: VideoPreview,
    index: usize,
    storyboard: bool,
    /// Keeps the stdin snapshot on disk for the lifetime of the viewer.
    _temp: Option<TempMediaFile>,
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
    kind: MediaKind,
    gif: Option<GifPlayback>,
    audio: Option<AudioPlayback>,
    video: Option<VideoPlayback>,
    note: Option<String>,
    svg_backend: Option<&'static str>,
}

impl ImageViewer {
    pub fn from_file(path: &Path, picker: Picker) -> Self {
        let mut viewer = Self::empty(picker);
        viewer.path = Some(path.to_path_buf());
        viewer.load_from_file(path);
        viewer
    }

    pub fn from_bytes(bytes: &[u8], picker: Picker) -> Self {
        let mut viewer = Self::empty(picker);
        viewer.file_size = bytes.len() as u64;
        viewer.load_from_bytes(bytes);
        viewer
    }

    fn empty(picker: Picker) -> Self {
        Self {
            path: None,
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
            kind: MediaKind::Raster,
            gif: None,
            audio: None,
            video: None,
            note: None,
            svg_backend: None,
        }
    }

    pub fn reload_from_file(&mut self, path: &Path) {
        self.shutdown();
        self.path = Some(path.to_path_buf());
        self.load_from_file(path);
    }

    fn reset_media_state(&mut self) {
        self.cached_proto = None;
        self.gif = None;
        self.audio = None;
        self.video = None;
        self.note = None;
        self.svg_backend = None;
        self.image = None;
        self.error = None;
        self.kind = MediaKind::Raster;
    }

    fn load_from_file(&mut self, path: &Path) {
        self.reset_media_state();
        self.file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let kind = kind_from_path(path)
            .or_else(|| sniff_path_magic(path))
            .unwrap_or(MediaKind::Raster);
        self.kind = kind;
        match kind {
            MediaKind::AudioMp3 | MediaKind::AudioFlac => self.load_audio_file(path, kind),
            MediaKind::VideoMp4 | MediaKind::VideoMkv => self.load_video_file(path, kind, None),
            MediaKind::Svg => match read_limited(path, MAX_IMAGE_BYTES) {
                Ok(bytes) => self.load_svg(&bytes),
                Err(err) => self.fail(err),
            },
            MediaKind::Gif | MediaKind::Raster => match read_limited(path, MAX_IMAGE_BYTES) {
                Ok(bytes) => self.load_from_bytes(&bytes),
                Err(err) => self.fail(err),
            },
        }
    }

    fn load_from_bytes(&mut self, bytes: &[u8]) {
        self.reset_media_state();
        self.file_size = bytes.len() as u64;
        if bytes.len() as u64 > MAX_IMAGE_BYTES
            && sniff_media_bytes(bytes).is_none_or(|k| !k.is_audio() && !k.is_video())
        {
            self.fail(format!(
                "Media payload exceeds {} byte limit",
                MAX_IMAGE_BYTES
            ));
            return;
        }

        if looks_like_svg(bytes) {
            self.kind = MediaKind::Svg;
            self.load_svg(bytes);
            return;
        }

        if let Some(kind) = sniff_media_bytes(bytes) {
            self.kind = kind;
            match kind {
                MediaKind::Gif => {
                    self.load_gif(bytes);
                    return;
                }
                MediaKind::Svg => {
                    self.load_svg(bytes);
                    return;
                }
                MediaKind::AudioMp3 | MediaKind::AudioFlac => {
                    self.load_audio_bytes(bytes, kind);
                    return;
                }
                MediaKind::VideoMp4 | MediaKind::VideoMkv => {
                    self.load_video_bytes(bytes, kind);
                    return;
                }
                MediaKind::Raster => {}
            }
        }

        self.decode_raster(bytes);
    }

    fn load_svg(&mut self, bytes: &[u8]) {
        self.format_name = "SVG".to_string();
        match render_svg(bytes) {
            Ok(rendered) => {
                self.svg_backend = Some(rendered.backend);
                self.note = rendered.note;
                self.set_image(rendered.image, "SVG");
            }
            Err(err) => self.fail(err),
        }
    }

    fn load_gif(&mut self, bytes: &[u8]) {
        match decode_gif(bytes) {
            Ok(anim) => {
                self.format_name = "GIF".to_string();
                self.pixel_width = anim.width;
                self.pixel_height = anim.height;
                self.color_type = "Rgba8".to_string();
                let first = anim.frames[0].image.clone();
                let playing = anim.frames.len() > 1;
                self.image = Some(first);
                self.error = None;
                if playing {
                    self.note = Some(format!(
                        "GIF animation • {} frames • Space pause",
                        anim.frames.len()
                    ));
                }
                self.gif = Some(GifPlayback {
                    anim,
                    index: 0,
                    playing,
                    last_switch: Instant::now(),
                });
            }
            Err(_) => self.decode_raster(bytes),
        }
    }

    fn load_audio_file(&mut self, path: &Path, kind: MediaKind) {
        self.format_name = kind.label().to_string();
        match probe_audio_path(path, kind) {
            Ok(info) => self.apply_audio(info, None),
            Err(err) => self.fail(err),
        }
    }

    fn load_audio_bytes(&mut self, bytes: &[u8], kind: MediaKind) {
        if bytes.len() > MAX_STDIN_MEDIA_BYTES {
            self.fail(format!(
                "Audio stdin exceeds {} byte limit",
                MAX_STDIN_MEDIA_BYTES
            ));
            return;
        }
        self.format_name = kind.label().to_string();
        match probe_audio_bytes(bytes, kind, bytes.len() as u64) {
            Ok(info) => {
                let ext = if kind == MediaKind::AudioFlac {
                    "flac"
                } else {
                    "mp3"
                };
                match TempMediaFile::write(bytes, ext) {
                    Ok(temp) => self.apply_audio(info, Some(temp)),
                    Err(err) => self.fail(err),
                }
            }
            Err(err) => self.fail(err),
        }
    }

    fn apply_audio(&mut self, info: AudioInfo, temp: Option<TempMediaFile>) {
        if let Some(cover) = &info.cover
            && let Ok(img) = decode_image_bytes(cover)
        {
            self.set_image(img, self.format_name.clone().as_str());
        } else {
            self.image = None;
            self.pixel_width = 0;
            self.pixel_height = 0;
            self.color_type = "audio".to_string();
            self.error = None;
        }
        self.audio = Some(AudioPlayback {
            info,
            player: None,
            temp,
            playing: false,
            message: None,
        });
    }

    fn load_video_file(&mut self, path: &Path, kind: MediaKind, temp: Option<TempMediaFile>) {
        self.format_name = kind.label().to_string();
        let preview = probe_and_preview(path, kind);
        if let Some(first) = preview.frames.first() {
            self.set_image(first.clone(), kind.label());
        } else {
            self.image = None;
            self.pixel_width = preview.info.width.unwrap_or(0);
            self.pixel_height = preview.info.height.unwrap_or(0);
            self.color_type = "video".to_string();
            self.error = preview.warning.clone();
        }
        if let Some(w) = &preview.warning {
            self.note = Some(w.clone());
        }
        self.video = Some(VideoPlayback {
            preview,
            index: 0,
            storyboard: false,
            _temp: temp,
        });
    }

    fn load_video_bytes(&mut self, bytes: &[u8], kind: MediaKind) {
        if bytes.len() > MAX_STDIN_MEDIA_BYTES {
            self.fail(format!(
                "Video stdin exceeds {} byte limit",
                MAX_STDIN_MEDIA_BYTES
            ));
            return;
        }
        let ext = if kind == MediaKind::VideoMkv {
            "mkv"
        } else {
            "mp4"
        };
        match TempMediaFile::write(bytes, ext) {
            Ok(temp) => {
                let path = temp.path.clone();
                self.load_video_file(&path, kind, Some(temp));
            }
            Err(err) => self.fail(err),
        }
    }

    fn decode_raster(&mut self, bytes: &[u8]) {
        let reader = match image::ImageReader::new(Cursor::new(bytes)).with_guessed_format() {
            Ok(r) => r,
            Err(err) => {
                self.fail(format!("Unrecognized image format: {err}"));
                return;
            }
        };
        self.format_name = reader
            .format()
            .map(format_name)
            .unwrap_or("IMAGE")
            .to_string();
        if reader.format() == Some(ImageFormat::Gif) {
            self.kind = MediaKind::Gif;
            self.load_gif(bytes);
            return;
        }

        let mut reader = reader;
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_RASTER_DIM);
        limits.max_image_height = Some(MAX_RASTER_DIM);
        limits.max_alloc = Some(MAX_DECODE_ALLOC);
        reader.limits(limits);

        match reader.decode() {
            Ok(dyn_img) => self.set_image(dyn_img, &self.format_name.clone()),
            Err(err) => self.fail(format!("Failed to decode image: {err}")),
        }
    }

    fn set_image(&mut self, dyn_img: DynamicImage, format: &str) {
        self.pixel_width = dyn_img.width();
        self.pixel_height = dyn_img.height();
        self.color_type = format!("{:?}", dyn_img.color());
        self.format_name = format.to_string();
        self.image = Some(dyn_img);
        self.error = None;
        self.cached_proto = None;
    }

    fn fail(&mut self, err: String) {
        self.image = None;
        self.error = Some(err);
        self.cached_proto = None;
    }

    pub fn is_loaded(&self) -> bool {
        self.image.is_some() || self.audio.is_some() || self.video.is_some()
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

    pub fn media_kind(&self) -> MediaKind {
        self.kind
    }

    pub fn is_capturing_input(&self) -> bool {
        false
    }

    pub fn current_line(&self) -> usize {
        1
    }

    pub fn goto_line(&mut self, _line_1based: usize) {}

    pub fn tick(&mut self) {
        self.advance_gif();
        if let Some(audio) = self.audio.as_mut()
            && let Some(player) = audio.player.as_mut()
            && !player.is_running()
        {
            audio.player = None;
            audio.playing = false;
        }
    }

    /// Stop helper processes and animation. Call when leaving the tab or quitting.
    pub fn shutdown(&mut self) {
        if let Some(gif) = self.gif.as_mut() {
            gif.playing = false;
        }
        if let Some(audio) = self.audio.as_mut() {
            if let Some(player) = audio.player.as_mut() {
                player.stop();
            }
            audio.player = None;
            audio.playing = false;
        }
        self.cached_proto = None;
    }

    fn advance_gif(&mut self) {
        let Some(gif) = self.gif.as_mut() else {
            return;
        };
        if !gif.playing || gif.anim.frames.len() <= 1 {
            return;
        }
        let mut changed = false;
        while gif.last_switch.elapsed() >= gif.anim.frames[gif.index].delay {
            gif.last_switch += gif.anim.frames[gif.index].delay;
            gif.index = (gif.index + 1) % gif.anim.frames.len();
            changed = true;
            if gif.last_switch.elapsed() > std::time::Duration::from_secs(2) {
                gif.last_switch = Instant::now();
                break;
            }
        }
        if changed {
            let frame = gif.anim.frames[gif.index].image.clone();
            self.image = Some(frame);
            self.cached_proto = None;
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

    fn toggle_play(&mut self) -> ViewerAction {
        if let Some(gif) = self.gif.as_mut() {
            gif.playing = !gif.playing;
            gif.last_switch = Instant::now();
            return ViewerAction::Status(if gif.playing {
                "GIF: playing".to_string()
            } else {
                "GIF: paused".to_string()
            });
        }
        if self.audio.is_some() {
            return self.toggle_audio();
        }
        ViewerAction::None
    }

    fn toggle_audio(&mut self) -> ViewerAction {
        let path = self.playback_path();
        let Some(audio) = self.audio.as_mut() else {
            return ViewerAction::None;
        };
        if audio.playing {
            if let Some(player) = audio.player.as_mut() {
                player.stop();
            }
            audio.player = None;
            audio.playing = false;
            audio.message = Some("Playback stopped".to_string());
            return ViewerAction::Status("Audio stopped".to_string());
        }
        let Some(path) = path else {
            audio.message = Some("No local path for playback".to_string());
            return ViewerAction::Status("Audio playback needs a local file".to_string());
        };
        match Playback::start(&path, audio.info.kind) {
            Ok(player) => {
                let backend = player.backend.clone();
                audio.player = Some(player);
                audio.playing = true;
                audio.message = Some(format!("Playing via {backend}"));
                ViewerAction::Status(format!("Audio playing ({backend})"))
            }
            Err(err) => {
                audio.message = Some(err.clone());
                ViewerAction::Status(err)
            }
        }
    }

    fn playback_path(&self) -> Option<PathBuf> {
        if let Some(path) = &self.path {
            return Some(path.clone());
        }
        self.audio
            .as_ref()
            .and_then(|a| a.temp.as_ref().map(|t| t.path.clone()))
    }

    fn select_video_frame(&mut self, delta: isize) {
        let frame = {
            let Some(video) = self.video.as_mut() else {
                return;
            };
            if video.preview.frames.is_empty() {
                return;
            }
            let len = video.preview.frames.len() as isize;
            let next = (video.index as isize + delta).rem_euclid(len) as usize;
            video.index = next;
            video.preview.frames[next].clone()
        };
        let label = self.format_name.clone();
        self.set_image(frame, &label);
    }

    fn toggle_storyboard(&mut self) -> ViewerAction {
        let (show_sheet, sheet, frame) = {
            let Some(video) = self.video.as_mut() else {
                return ViewerAction::None;
            };
            video.storyboard = !video.storyboard;
            let show_sheet = video.storyboard;
            let idx = video.index;
            let sheet = if show_sheet {
                compose_storyboard(&video.preview.frames)
            } else {
                None
            };
            let frame = if show_sheet {
                None
            } else {
                video.preview.frames.get(idx).cloned()
            };
            (show_sheet, sheet, frame)
        };
        let label = self.format_name.clone();
        if show_sheet {
            if let Some(sheet) = sheet {
                self.set_image(sheet, &label);
            }
            ViewerAction::Status("Storyboard".to_string())
        } else {
            if let Some(frame) = frame {
                self.set_image(frame, &label);
            }
            ViewerAction::Status("Preview frame".to_string())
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
                if self.video.is_some() {
                    self.select_video_frame(1);
                    return ViewerAction::Status("Next storyboard frame".to_string());
                }
                self.pan_x = self.pan_x.saturating_sub(4);
            }
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                if self.video.is_some() {
                    self.select_video_frame(-1);
                    return ViewerAction::Status("Previous storyboard frame".to_string());
                }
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
            (KeyCode::Char(' '), KeyModifiers::NONE) => {
                return self.toggle_play();
            }
            (KeyCode::Char('b'), KeyModifiers::NONE) => {
                return self.toggle_storyboard();
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                if self.video.is_some() {
                    self.select_video_frame(1);
                    return ViewerAction::Status("Next storyboard frame".to_string());
                }
            }
            (KeyCode::Char('N'), KeyModifiers::NONE) => {
                if self.video.is_some() {
                    self.select_video_frame(-1);
                    return ViewerAction::Status("Previous storyboard frame".to_string());
                }
            }
            (KeyCode::Char('s'), KeyModifiers::NONE) => {
                self.shutdown();
                return ViewerAction::Status("Media stopped".to_string());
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
        self.tick();
        if area.height == 0 || area.width == 0 {
            return;
        }

        let info_rows = if self.show_info && area.height >= 3 {
            if self.audio.is_some() || self.video.is_some() || self.note.is_some() {
                3.min(area.height.saturating_sub(2)).max(1)
            } else {
                1
            }
        } else {
            0
        };

        let (img_area, info_area) = if info_rows > 0 {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(2), Constraint::Length(info_rows)])
                .split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };

        if self.image.is_none()
            && (self.audio.is_some() || self.video.is_some() || self.error.is_some())
        {
            let text = self.panel_text();
            let msg = Paragraph::new(text)
                .style(Style::default().fg(theme.fg).bg(theme.bg))
                .wrap(Wrap { trim: false });
            frame.render_widget(msg, img_area);
        } else if let Some(err) = &self.error {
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
                    (
                        cx.min(i16::MAX as u16) as i16,
                        cy.min(i16::MAX as u16) as i16,
                    )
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
            let lines = self.info_lines(theme);
            frame.render_widget(
                Paragraph::new(lines).style(Style::default().bg(theme.surface_alt)),
                ia,
            );
        }
    }

    fn panel_text(&self) -> String {
        if let Some(err) = &self.error
            && self.audio.is_none()
            && self.video.is_none()
        {
            return format!("\n  ✖ {err}");
        }
        let mut lines = vec![String::new()];
        if let Some(audio) = &self.audio {
            lines.push(format!("  {} audio", audio.info.kind.label()));
            if let Some(title) = &audio.info.tags.title {
                lines.push(format!("  Title:  {title}"));
            }
            if let Some(artist) = &audio.info.tags.artist {
                lines.push(format!("  Artist: {artist}"));
            }
            if let Some(album) = &audio.info.tags.album {
                lines.push(format!("  Album:  {album}"));
            }
            lines.push(format!("  Duration: {}", audio.info.duration_label()));
            if let Some(br) = audio.info.bitrate_kbps {
                lines.push(format!("  Bitrate: {br} kbps"));
            }
            lines.push("  Space: play/pause • s: stop".to_string());
            if let Some(msg) = &audio.message {
                lines.push(format!("  {msg}"));
            }
        }
        if let Some(video) = &self.video {
            lines.push(format!("  {} video preview", self.format_name));
            lines.push(format!(
                "  Duration: {}",
                video.preview.info.duration_label()
            ));
            if let (Some(w), Some(h)) = (video.preview.info.width, video.preview.info.height) {
                lines.push(format!("  Frame: {w}×{h}"));
            }
            if let Some(codec) = &video.preview.info.codec {
                lines.push(format!("  Codec: {codec}"));
            }
            lines.push("  h/l or n/N: frames • b: storyboard".to_string());
            if let Some(w) = &video.preview.warning {
                lines.push(format!("  {w}"));
            }
        }
        if let Some(note) = &self.note {
            lines.push(format!("  {note}"));
        }
        lines.join("\n")
    }

    fn info_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let zoom_str = match self.zoom {
            ZoomMode::Fit => "Fit".to_string(),
            ZoomMode::Scale(s) => format!("{:.0}%", s * 100.0),
        };
        let aspect = if self.pixel_height > 0 {
            format!(
                "{:.2}:1",
                f64::from(self.pixel_width) / f64::from(self.pixel_height)
            )
        } else {
            "-".to_string()
        };
        let path_display = self
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "<stdin>".to_string());
        let mut extra = String::new();
        if let Some(gif) = &self.gif {
            extra.push_str(&format!(
                " • frame {}/{} • {}",
                gif.index + 1,
                gif.anim.frames.len(),
                if gif.playing { "play" } else { "pause" }
            ));
        }
        if let Some(audio) = &self.audio {
            extra.push_str(&format!(
                " • {} • {}",
                audio.info.duration_label(),
                if audio.playing { "playing" } else { "stopped" }
            ));
            if let Some(title) = &audio.info.tags.title {
                extra.push_str(&format!(" • {title}"));
            }
        }
        if let Some(video) = &self.video {
            extra.push_str(&format!(
                " • {} • frame {}/{}",
                video.preview.info.duration_label(),
                video.index + 1,
                video.preview.frames.len().max(1)
            ));
        }
        if let Some(backend) = self.svg_backend {
            extra.push_str(&format!(" • svg:{backend}"));
        }

        let mut lines = vec![Line::from(vec![
            Span::styled(
                format!(" {} ", self.format_name),
                Style::default()
                    .fg(theme.selection_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    " {}×{}px ({aspect}) • {} • {} • Zoom: {zoom_str} • {} • {path_display}{extra}",
                    self.pixel_width,
                    self.pixel_height,
                    self.color_type,
                    human_size(self.file_size),
                    self.protocol_label(),
                ),
                Style::default().fg(theme.fg).bg(theme.surface_alt),
            ),
        ])];
        if let Some(note) = &self.note {
            lines.push(Line::from(Span::styled(
                format!(" {note}"),
                Style::default().fg(theme.muted).bg(theme.surface_alt),
            )));
        }
        if let Some(audio) = &self.audio {
            let tags = format!(
                " {} — {}  [{}]",
                audio
                    .info
                    .tags
                    .artist
                    .clone()
                    .unwrap_or_else(|| "Unknown artist".into()),
                audio
                    .info
                    .tags
                    .album
                    .clone()
                    .unwrap_or_else(|| "Unknown album".into()),
                audio.info.duration_label()
            );
            lines.push(Line::from(Span::styled(
                tags,
                Style::default().fg(theme.fg).bg(theme.surface_alt),
            )));
        }
        lines
    }

    pub fn status_left(&self) -> String {
        if self.error.is_some() && self.audio.is_none() && self.video.is_none() {
            "Image decode error".to_string()
        } else if let Some(audio) = &self.audio {
            format!(
                "{} • {} • {}",
                self.format_name,
                audio.info.duration_label(),
                human_size(self.file_size)
            )
        } else if let Some(video) = &self.video {
            format!(
                "{} • {} • {}",
                self.format_name,
                video.preview.info.duration_label(),
                human_size(self.file_size)
            )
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
        let mut keys = vec![
            ("z / Enter", "Toggle Fit-to-window / 1:1 pixel scale"),
            ("+ / - / 0", "Zoom in / zoom out / reset to Fit"),
            ("h / j / k / l", "Pan image when zoomed"),
            ("i", "Toggle image metadata bar"),
            ("p / y", "Copy image path"),
            ("Mouse wheel", "Zoom in / out"),
        ];
        if self.gif.as_ref().is_some_and(|g| g.anim.frames.len() > 1) {
            keys.push(("Space", "Pause / resume GIF animation"));
        }
        if self.audio.is_some() {
            keys.push(("Space", "Play / pause audio"));
            keys.push(("s", "Stop audio playback"));
        }
        if self.video.is_some() {
            keys.push(("h / l, n / N", "Previous / next storyboard frame"));
            keys.push(("b", "Toggle storyboard sheet"));
        }
        keys
    }
}

impl Drop for ImageViewer {
    fn drop(&mut self) {
        self.shutdown();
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

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Failed to read image: {e}"))?;
    if meta.len() > limit {
        return Err(format!(
            "File is {} bytes, above the {} byte media limit",
            meta.len(),
            limit
        ));
    }
    std::fs::read(path).map_err(|e| format!("Failed to read image: {e}"))
}

fn sniff_path_magic(path: &Path) -> Option<MediaKind> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = [0u8; 512];
    let n = std::io::Read::read(&mut file, &mut buf).ok()?;
    sniff_media_bytes(&buf[..n])
}

fn decode_image_bytes(bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_RASTER_DIM);
    limits.max_image_height = Some(MAX_RASTER_DIM);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

fn compose_storyboard(frames: &[DynamicImage]) -> Option<DynamicImage> {
    if frames.is_empty() {
        return None;
    }
    let thumb_w = 160u32;
    let thumb_h = 90u32;
    let cols = 4u32.min(frames.len() as u32).max(1);
    let rows = (frames.len() as u32).div_ceil(cols);
    let mut canvas = image::RgbaImage::from_pixel(
        cols * thumb_w,
        rows * thumb_h,
        image::Rgba([16, 16, 20, 255]),
    );
    for (i, frame) in frames.iter().enumerate() {
        let thumb = frame.thumbnail(thumb_w, thumb_h).to_rgba8();
        let col = (i as u32) % cols;
        let row = (i as u32) / cols;
        let ox = col * thumb_w + (thumb_w.saturating_sub(thumb.width())) / 2;
        let oy = row * thumb_h + (thumb_h.saturating_sub(thumb.height())) / 2;
        image::imageops::overlay(&mut canvas, &thumb, i64::from(ox), i64::from(oy));
    }
    Some(DynamicImage::ImageRgba8(canvas))
}
