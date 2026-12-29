//! Resource limits for media decoding, rasterization, and helper processes.

/// Maximum on-disk or in-memory raster/SVG/GIF payload loaded into the viewer.
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum SVG source size accepted by the rasterizer.
pub const MAX_SVG_BYTES: usize = 4 * 1024 * 1024;

/// Maximum GIF / animation frames kept in memory.
pub const MAX_GIF_FRAMES: usize = 240;

/// Maximum decoded RGBA bytes retained for an animation.
pub const MAX_ANIMATION_BYTES: u64 = 48 * 1024 * 1024;

/// Maximum width or height of a decoded raster.
pub const MAX_RASTER_DIM: u32 = 8192;

/// Maximum allocation reported to the `image` decoder.
pub const MAX_DECODE_ALLOC: u64 = 64 * 1024 * 1024;

/// Maximum SVG raster edge after fitting the viewBox.
pub const MAX_SVG_RASTER_DIM: u32 = 2048;

/// Bytes read from an audio file while parsing tags and cover art.
pub const MAX_AUDIO_META_BYTES: u64 = 12 * 1024 * 1024;

/// Maximum cover-art payload extracted from tags.
pub const MAX_COVER_BYTES: usize = 8 * 1024 * 1024;

/// Stdin snapshot larger than this is rejected for audio/video.
pub const MAX_STDIN_MEDIA_BYTES: usize = 64 * 1024 * 1024;

/// Storyboard frames extracted from a video.
pub const STORYBOARD_FRAMES: usize = 8;

/// Preview / storyboard thumbnail edge.
pub const PREVIEW_MAX_EDGE: u32 = 640;

/// Helper process wall-clock timeout.
pub const TOOL_TIMEOUT_MS: u64 = 8_000;

/// Maximum stdout captured from a helper process.
pub const MAX_TOOL_STDOUT: usize = 16 * 1024 * 1024;

/// Default GIF delay when the file stores 0.
pub const DEFAULT_GIF_DELAY_MS: u64 = 100;

/// Minimum GIF delay to avoid a busy redraw loop.
pub const MIN_GIF_DELAY_MS: u64 = 20;
