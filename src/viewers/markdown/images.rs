use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageReader, Limits};
use ratatui::layout::Size;
use ratatui_image::Resize;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::sliced::SlicedProtocol;

use super::parser::ImageRef;
use super::safety::{
    MAX_IMAGE_ALLOC, MAX_IMAGE_EDGE, MAX_IMAGE_FILE_BYTES, MAX_IMAGES, PathGuardError,
    confine_document_path, path_needs_outside_consent, resolve_local_path_unconfined,
};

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

    pub fn picker(&self) -> &Picker {
        &self.picker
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
            let entry = if idx >= MAX_IMAGES {
                ImageEntry::Missing {
                    alt: img.alt.clone(),
                    url: img.url.clone(),
                    resolved_path: PathBuf::new(),
                    reason: "image count exceeds limit".to_string(),
                }
            } else {
                load_single_image(img, base_dir)
            };
            self.entries.insert(idx, entry);
        }
    }

    pub fn get(&self, idx: usize) -> Option<&ImageEntry> {
        self.entries.get(&idx)
    }

    /// Load an image that sits outside the document directory after the user confirms.
    pub fn load_outside_with_consent(
        &mut self,
        idx: usize,
        img: &ImageRef,
        base_dir: Option<&Path>,
    ) -> Result<(), String> {
        if !path_needs_outside_consent(&img.url, base_dir) {
            return Err("image does not need outside-directory consent".to_string());
        }
        let resolved =
            resolve_local_path_unconfined(&img.url, base_dir).map_err(|err| match err {
                PathGuardError::Remote => "remote image is not fetched".to_string(),
                PathGuardError::Rejected(reason) => reason,
            })?;
        let entry = load_resolved_image(img, resolved);
        self.entries.insert(idx, entry);
        Ok(())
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
        Some(Size::new(
            cols.min(max_cols.max(4)),
            rows.min(max_rows.max(2)),
        ))
    }

    /// Ensure an inline `SlicedProtocol` is built and cached for the target cell box.
    pub fn ensure_inline_protocol(&mut self, idx: usize, target: Size) -> Option<&SlicedProtocol> {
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
    pub fn ensure_modal_protocol(&mut self, idx: usize, target: Size) -> Option<&SlicedProtocol> {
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
    confine_document_path(url, base_dir).ok()
}

pub fn image_awaits_outside_consent(entry: &ImageEntry) -> bool {
    matches!(
        entry,
        ImageEntry::Missing { reason, .. }
            if reason.contains("explicit consent") || reason.contains("escape")
    )
}

fn decode_limited(path: &Path) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::open(path).map_err(|e| e.to_string())?;
    reader = reader.with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

fn load_single_image(img: &ImageRef, base_dir: Option<&Path>) -> ImageEntry {
    let resolved = match confine_document_path(&img.url, base_dir) {
        Ok(path) => path,
        Err(PathGuardError::Remote) => {
            return ImageEntry::Remote {
                alt: img.alt.clone(),
                url: img.url.clone(),
            };
        }
        Err(PathGuardError::Rejected(reason)) => {
            let resolved_path = resolve_local_path_unconfined(&img.url, base_dir)
                .unwrap_or_else(|_| PathBuf::from(img.url.trim()));
            let reason = if path_needs_outside_consent(&img.url, base_dir) {
                format!("{reason}; press I to load with explicit consent")
            } else {
                reason
            };
            return ImageEntry::Missing {
                alt: img.alt.clone(),
                url: img.url.clone(),
                resolved_path,
                reason,
            };
        }
    };
    load_resolved_image(img, resolved)
}

fn load_resolved_image(img: &ImageRef, resolved: PathBuf) -> ImageEntry {
    let meta = match fs::metadata(&resolved) {
        Ok(meta) => meta,
        Err(_) => {
            return ImageEntry::Missing {
                alt: img.alt.clone(),
                url: img.url.clone(),
                resolved_path: resolved,
                reason: "file not found".to_string(),
            };
        }
    };
    if !meta.is_file() {
        return ImageEntry::Missing {
            alt: img.alt.clone(),
            url: img.url.clone(),
            resolved_path: resolved,
            reason: "not a regular file".to_string(),
        };
    }
    if meta.len() > MAX_IMAGE_FILE_BYTES {
        return ImageEntry::Missing {
            alt: img.alt.clone(),
            url: img.url.clone(),
            resolved_path: resolved,
            reason: "image exceeds 16 MiB".to_string(),
        };
    }

    match decode_limited(&resolved) {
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
