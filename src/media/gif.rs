//! GIF animation decoding with frame and memory limits.

use std::io::Cursor;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, Limits};

use super::limits::{
    DEFAULT_GIF_DELAY_MS, MAX_ANIMATION_BYTES, MAX_DECODE_ALLOC, MAX_GIF_FRAMES, MAX_RASTER_DIM,
    MIN_GIF_DELAY_MS,
};

#[derive(Clone)]
pub struct GifFrame {
    pub image: DynamicImage,
    pub delay: Duration,
}

pub struct GifAnimation {
    pub frames: Vec<GifFrame>,
    pub width: u32,
    pub height: u32,
}

pub fn decode_gif(bytes: &[u8]) -> Result<GifAnimation, String> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes)).map_err(|e| format!("GIF: {e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_RASTER_DIM);
    limits.max_image_height = Some(MAX_RASTER_DIM);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    decoder
        .set_limits(limits)
        .map_err(|e| format!("GIF limits: {e}"))?;

    let mut frames = Vec::new();
    let mut total_bytes = 0u64;
    let mut width = 0u32;
    let mut height = 0u32;

    for item in decoder.into_frames() {
        if frames.len() >= MAX_GIF_FRAMES {
            break;
        }
        let frame = item.map_err(|e| format!("GIF frame: {e}"))?;
        let (numer, denom) = frame.delay().numer_denom_ms();
        let mut delay_ms = if denom == 0 {
            DEFAULT_GIF_DELAY_MS
        } else {
            u64::from(numer) / u64::from(denom.max(1))
        };
        if delay_ms == 0 {
            delay_ms = DEFAULT_GIF_DELAY_MS;
        }
        delay_ms = delay_ms.max(MIN_GIF_DELAY_MS);

        let buf = frame.into_buffer();
        width = buf.width();
        height = buf.height();
        let frame_bytes = u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(4);
        if total_bytes.saturating_add(frame_bytes) > MAX_ANIMATION_BYTES && !frames.is_empty() {
            break;
        }
        total_bytes = total_bytes.saturating_add(frame_bytes);
        frames.push(GifFrame {
            image: DynamicImage::ImageRgba8(buf),
            delay: Duration::from_millis(delay_ms),
        });
    }

    if frames.is_empty() {
        return Err("GIF contains no frames".to_string());
    }
    Ok(GifAnimation {
        frames,
        width,
        height,
    })
}

/// Encode a short RGBA animation. Used by tests and fixtures.
pub fn encode_gif(frames: &[(image::RgbaImage, u16)]) -> Result<Vec<u8>, String> {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame};

    if frames.is_empty() {
        return Err("no frames to encode".to_string());
    }
    let mut out = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut out);
        encoder
            .set_repeat(Repeat::Infinite)
            .map_err(|e| format!("GIF encode: {e}"))?;
        for (img, delay_ms) in frames {
            let frame = Frame::from_parts(
                img.clone(),
                0,
                0,
                Delay::from_numer_denom_ms(u32::from((*delay_ms).max(1)), 1),
            );
            encoder
                .encode_frame(frame)
                .map_err(|e| format!("GIF encode frame: {e}"))?;
        }
    }
    Ok(out)
}
