//! Path and magic-byte detection for media formats owned by this role.

use std::path::Path;

/// Kind of media payload the viewer can present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Raster,
    Gif,
    Svg,
    AudioMp3,
    AudioFlac,
    VideoMp4,
    VideoMkv,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Raster => "IMAGE",
            MediaKind::Gif => "GIF",
            MediaKind::Svg => "SVG",
            MediaKind::AudioMp3 => "MP3",
            MediaKind::AudioFlac => "FLAC",
            MediaKind::VideoMp4 => "MP4",
            MediaKind::VideoMkv => "MKV",
        }
    }

    pub fn is_audio(self) -> bool {
        matches!(self, MediaKind::AudioMp3 | MediaKind::AudioFlac)
    }

    pub fn is_video(self) -> bool {
        matches!(self, MediaKind::VideoMp4 | MediaKind::VideoMkv)
    }

    pub fn is_timed_visual(self) -> bool {
        matches!(
            self,
            MediaKind::Gif | MediaKind::VideoMp4 | MediaKind::VideoMkv
        )
    }
}

/// Detect media kind from a filesystem path extension.
pub fn kind_from_path(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "ico" | "tif" | "tiff" => MediaKind::Raster,
        "gif" => MediaKind::Gif,
        "svg" => MediaKind::Svg,
        "mp3" => MediaKind::AudioMp3,
        "flac" => MediaKind::AudioFlac,
        "mp4" | "m4v" => MediaKind::VideoMp4,
        "mkv" | "webm" => MediaKind::VideoMkv,
        _ => return None,
    })
}

/// True when the path is any media type handled by this role, including classic rasters.
pub fn is_media_path(path: &Path) -> bool {
    kind_from_path(path).is_some()
}

/// True for SVG / audio / video that the current `Format::detect` does not treat as images.
pub fn is_extended_media_path(path: &Path) -> bool {
    matches!(
        kind_from_path(path),
        Some(
            MediaKind::Svg
                | MediaKind::AudioMp3
                | MediaKind::AudioFlac
                | MediaKind::VideoMp4
                | MediaKind::VideoMkv
        )
    )
}

/// Sniff media magic bytes. Raster formats already covered by `Format::is_image_bytes`
/// are returned as [`MediaKind::Raster`] or [`MediaKind::Gif`].
pub fn sniff_media_bytes(bytes: &[u8]) -> Option<MediaKind> {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(MediaKind::Gif);
    }
    if looks_like_svg(bytes) {
        return Some(MediaKind::Svg);
    }
    if bytes.starts_with(b"fLaC") {
        return Some(MediaKind::AudioFlac);
    }
    if bytes.starts_with(b"ID3") || looks_like_mp3_frame(bytes) {
        return Some(MediaKind::AudioMp3);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return Some(MediaKind::VideoMp4);
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(MediaKind::VideoMkv);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || (bytes.starts_with(b"BM") && bytes.len() >= 26)
        || bytes.starts_with(b"II*\x00")
        || bytes.starts_with(b"MM\x00*")
    {
        return Some(MediaKind::Raster);
    }
    None
}

/// Detect SVG markup after an optional UTF-8 BOM and XML declaration.
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with("<svg") || trimmed.starts_with("<SVG") {
        return true;
    }
    if trimmed.starts_with("<?xml") || trimmed.starts_with("<!DOCTYPE") {
        let head = trimmed.get(..trimmed.len().min(2048)).unwrap_or(trimmed);
        let lower = head.to_ascii_lowercase();
        return lower.contains("<svg");
    }
    false
}

fn looks_like_mp3_frame(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || bytes[0] != 0xFF || (bytes[1] & 0xE0) != 0xE0 {
        return false;
    }
    // MPEG version 01 and layer 00 are reserved.
    if (bytes[1] & 0x18) == 0x08 || (bytes[1] & 0x06) == 0 {
        return false;
    }
    let bitrate_idx = bytes[2] >> 4;
    let sample_idx = (bytes[2] >> 2) & 0x03;
    bitrate_idx != 0x0F && sample_idx != 0x03
}
