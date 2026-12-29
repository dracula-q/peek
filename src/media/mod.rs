//! Media helpers for Peek: sniffing, GIF animation, SVG raster, audio tags, video storyboard.
//!
//! Heavy helpers (`ffmpeg`, `ffprobe`, `ffplay`, `resvg`, `rsvg-convert`, `mpv`) are optional
//! and resolved lazily through `PATH`. Nothing here talks to the network.

pub mod audio;
pub mod gif;
pub mod limits;
pub mod playback;
pub mod sniff;
pub mod svg;
pub mod svg_raster;
pub mod tools;
pub mod video;

pub use audio::{AudioInfo, format_duration, probe_audio_bytes, probe_audio_path};
pub use gif::{GifAnimation, decode_gif, encode_gif};
pub use limits::*;
pub use playback::Playback;
pub use sniff::{
    MediaKind, is_extended_media_path, is_media_path, kind_from_path, looks_like_svg,
    sniff_media_bytes,
};
pub use svg::{SvgRender, render_svg, sanitize_svg};
pub use video::{VideoInfo, VideoPreview, parse_ffprobe_json, probe_and_preview, probe_video};

/// Palette command exported for the future command palette (`Ctrl-p`).
#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub keys: &'static str,
}

pub fn commands() -> &'static [CommandSpec] {
    &[
        CommandSpec {
            id: "media.play_pause",
            title: "Media: play/pause animation or audio",
            keys: "Space",
        },
        CommandSpec {
            id: "media.storyboard",
            title: "Media: toggle video storyboard",
            keys: "b",
        },
        CommandSpec {
            id: "media.next_frame",
            title: "Media: next storyboard frame",
            keys: "n",
        },
        CommandSpec {
            id: "media.prev_frame",
            title: "Media: previous storyboard frame",
            keys: "N",
        },
        CommandSpec {
            id: "media.stop",
            title: "Media: stop playback and free helpers",
            keys: "s",
        },
    ]
}
