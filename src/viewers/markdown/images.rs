use std::collections::HashMap;
use std::path::{Path, PathBuf};

use image::DynamicImage;
use ratatui::layout::Size;
use ratatui_image::Resize;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::sliced::SlicedProtocol;

use super::parser::ImageRef;

pub enum ImageEntry {
    Loaded {
        alt: String,
        url: String,
        resolved_path: PathBuf,
        pixel_width: u32,
        pixel_height: u32,
        image: DynamicImage,
        cached_inline: Option<(Size, SlicedProtocol)>,
        cached_modal: Option<(Size, SlicedProtocol)>,
    },
    Remote {
        alt: String,
        url: String,
    },
    Missing {
        alt: String,
        url: String,
        resolved_path: PathBuf,
        reason: String,
    },
}

impl ImageEntry {
    pub fn alt(&self) -> &str {
        match self {
            ImageEntry::Loaded { alt, .. }
            | ImageEntry::Remote { alt, .. }
            | ImageEntry::Missing { alt, .. } => alt,
        }
    }

    pub fn url(&self) -> &str {
        match self {
            ImageEntry::Loaded { url, .. }
            | ImageEntry::Remote { url, .. }
            | ImageEntry::Missing { url, .. } => url,
        }
    }

    pub fn info_summary(&self, protocol_label: &str) -> String {
        match self {
            ImageEntry::Loaded {
                resolved_path,
                pixel_width,
                pixel_height,
                ..
            } => format!(
                "{} • {}×{}px • {}",
                resolved_path.display(),
                pixel_width,
                pixel_height,
                protocol_label
            ),
            ImageEntry::Remote { url, .. } => format!("Remote URL (not fetched): {url}"),
            ImageEntry::Missing {
                resolved_path,
                reason,
                ..
            } => format!("Unavailable ({}): {reason}", resolved_path.display()),
        }
    }
}

pub struct ImageManager {
    picker: Picker,
    entries: HashMap<usize, ImageEntry>,
}

impl ImageManager {
    pub fn new(picker: Picker) -> Self {
        Self {
            picker,
            entries: HashMap::new(),
        }
    }

    pub fn protocol_label(&self) -> &'static str {
        match self.picker.protocol_type() {
            ProtocolType::Kitty => "Kitty Graphics",
            ProtocolType::Sixel => "Sixel",
            ProtocolType::Iterm2 => "iTerm2",
            ProtocolType::Halfblocks => "Halfblocks",
        }
    }

    pub fn load_all(&mut self, images: &[ImageRef], base_dir: Option<&Path>) {
        self.entries.clear();
        for (idx, img) in images.iter().enumerate() {
            let entry = load_single_image(img, base_dir);
            self.entries.insert(idx, entry);
        }
    }

    pub fn get(&self, idx: usize) -> Option<&ImageEntry> {
        self.entries.get(&idx)
    }

    /// Estimate inline terminal cell size (cols, rows) for a loaded image within max bounds.
    pub fn estimate_cell_size(&self, idx: usize, max_cols: u16, max_rows: u16) -> Option<Size> {
        let ImageEntry::Loaded {
            pixel_width,
            pixel_height,
            ..
        } = self.entries.get(&idx)?
        else {
            return None;
        };

        let fs = self.picker.font_size();
        let fw = fs.width.max(1) as f64;
        let fh = fs.height.max(1) as f64;

        let natural_cols = (*pixel_width as f64 / fw).ceil().max(4.0);
        let natural_rows = (*pixel_height as f64 / fh).ceil().max(2.0);

        let scale_w = (max_cols.max(4) as f64) / natural_cols;
        let scale_h = (max_rows.max(2) as f64) / natural_rows;
        let scale = scale_w.min(scale_h).min(1.0);

        let cols = (natural_cols * scale).round().max(4.0) as u16;
        let rows = (natural_rows * scale).round().max(2.0) as u16;
        Some(Size::new(cols.min(max_cols.max(4)), rows.min(max_rows.max(2))))
    }

    /// Ensure an inline `SlicedProtocol` is built and cached for the target cell box.
    pub fn ensure_inline_protocol(
        &mut self,
        idx: usize,
        target: Size,
    ) -> Option<&SlicedProtocol> {
        let picker = &self.picker;
        let entry = self.entries.get_mut(&idx)?;
        let ImageEntry::Loaded {
            image,
            cached_inline,
            ..
        } = entry
        else {
            return None;
        };

        let needs_rebuild = match cached_inline {
            Some((sz, _)) => *sz != target,
            None => true,
        };
        if needs_rebuild
            && let Ok(proto) =
                SlicedProtocol::new_with_resize(picker, image.clone(), target, Resize::Fit(None))
        {
            *cached_inline = Some((target, proto));
        }
        cached_inline.as_ref().map(|(_, p)| p)
    }

    /// Ensure a larger modal `SlicedProtocol` is built and cached for the inspector popup.
    pub fn ensure_modal_protocol(
        &mut self,
        idx: usize,
        target: Size,
    ) -> Option<&SlicedProtocol> {
        let picker = &self.picker;
        let entry = self.entries.get_mut(&idx)?;
        let ImageEntry::Loaded {
            image,
            cached_modal,
            ..
        } = entry
        else {
            return None;
        };

        let needs_rebuild = match cached_modal {
            Some((sz, _)) => *sz != target,
            None => true,
        };
        if needs_rebuild
            && let Ok(proto) =
                SlicedProtocol::new_with_resize(picker, image.clone(), target, Resize::Fit(None))
        {
            *cached_modal = Some((target, proto));
        }
        cached_modal.as_ref().map(|(_, p)| p)
    }
}

pub fn resolve_image_path(url: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = url.trim();
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
    {
        return None;
    }
    let clean = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    let path = Path::new(clean);
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else if let Some(dir) = base_dir {
        Some(dir.join(path))
    } else {
        Some(path.to_path_buf())
    }
}

fn load_single_image(img: &ImageRef, base_dir: Option<&Path>) -> ImageEntry {
    let Some(resolved) = resolve_image_path(&img.url, base_dir) else {
        return ImageEntry::Remote {
            alt: img.alt.clone(),
            url: img.url.clone(),
        };
    };

    if !resolved.exists() {
        return ImageEntry::Missing {
            alt: img.alt.clone(),
            url: img.url.clone(),
            resolved_path: resolved,
            reason: "file not found".to_string(),
        };
    }

    match image::ImageReader::open(&resolved)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())
        .and_then(|r| r.decode().map_err(|e| e.to_string()))
    {
        Ok(dyn_img) => ImageEntry::Loaded {
            alt: img.alt.clone(),
            url: img.url.clone(),
            resolved_path: resolved,
            pixel_width: dyn_img.width(),
            pixel_height: dyn_img.height(),
            image: dyn_img,
            cached_inline: None,
            cached_modal: None,
        },
        Err(reason) => ImageEntry::Missing {
            alt: img.alt.clone(),
            url: img.url.clone(),
            resolved_path: resolved,
            reason,
        },
    }
}
