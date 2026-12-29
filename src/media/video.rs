//! Video preview, metadata, and storyboard via optional ffprobe/ffmpeg.

use std::ffi::OsStr;
use std::path::Path;

use image::DynamicImage;
use serde_json::Value;

use super::audio::format_duration;
use super::limits::{PREVIEW_MAX_EDGE, STORYBOARD_FRAMES};
use super::sniff::MediaKind;
use super::tools::{default_timeout, find_bin, run_capture};

#[derive(Debug, Clone, Default)]
pub struct VideoInfo {
    pub duration_secs: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub codec: Option<String>,
    pub fps: Option<f64>,
    pub bitrate_kbps: Option<u32>,
    pub audio_codec: Option<String>,
    pub format_name: Option<String>,
}

impl VideoInfo {
    pub fn duration_label(&self) -> String {
        self.duration_secs
            .map(format_duration)
            .unwrap_or_else(|| "--:--".to_string())
    }
}

pub struct VideoPreview {
    pub info: VideoInfo,
    pub frames: Vec<DynamicImage>,
    pub timestamps: Vec<f64>,
    pub warning: Option<String>,
}

pub fn probe_and_preview(path: &Path, kind: MediaKind) -> VideoPreview {
    let mut warning = None;
    let info = match probe_video(path) {
        Ok(info) => info,
        Err(err) => {
            warning = Some(err);
            VideoInfo {
                format_name: Some(kind.label().to_string()),
                ..VideoInfo::default()
            }
        }
    };

    let mut frames = Vec::new();
    let mut timestamps = Vec::new();
    match extract_storyboard(path, info.duration_secs) {
        Ok((f, t)) => {
            frames = f;
            timestamps = t;
        }
        Err(err) => {
            warning = Some(match warning {
                Some(prev) => format!("{prev}; {err}"),
                None => err,
            });
        }
    }

    VideoPreview {
        info,
        frames,
        timestamps,
        warning,
    }
}

pub fn probe_video(path: &Path) -> Result<VideoInfo, String> {
    let Some(bin) = find_bin("ffprobe") else {
        return Err(
            "ffprobe не найден в PATH. Установите ffmpeg для метаданных видео.".to_string(),
        );
    };
    let args = [
        OsStr::new("-v"),
        OsStr::new("quiet"),
        OsStr::new("-print_format"),
        OsStr::new("json"),
        OsStr::new("-show_format"),
        OsStr::new("-show_streams"),
        path.as_os_str(),
    ];
    let stdout = run_capture(&bin, &args, None, default_timeout())?;
    parse_ffprobe_json(&stdout)
}

pub fn parse_ffprobe_json(bytes: &[u8]) -> Result<VideoInfo, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("ffprobe json: {e}"))?;
    let mut info = VideoInfo::default();
    if let Some(fmt) = value.get("format") {
        info.format_name = fmt
            .get("format_name")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        info.duration_secs = fmt
            .get("duration")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok());
        info.bitrate_kbps = fmt
            .get("bit_rate")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .map(|b| (b / 1000) as u32);
    }
    if let Some(streams) = value.get("streams").and_then(Value::as_array) {
        for stream in streams {
            let codec_type = stream
                .get("codec_type")
                .and_then(Value::as_str)
                .unwrap_or("");
            if codec_type == "video" && info.codec.is_none() {
                info.codec = stream
                    .get("codec_name")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                info.width = stream
                    .get("width")
                    .and_then(Value::as_u64)
                    .map(|v| v as u32);
                info.height = stream
                    .get("height")
                    .and_then(Value::as_u64)
                    .map(|v| v as u32);
                info.fps = stream
                    .get("avg_frame_rate")
                    .and_then(Value::as_str)
                    .and_then(parse_rate);
                if info.duration_secs.is_none() {
                    info.duration_secs = stream
                        .get("duration")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse().ok());
                }
            } else if codec_type == "audio" && info.audio_codec.is_none() {
                info.audio_codec = stream
                    .get("codec_name")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            }
        }
    }
    Ok(info)
}

fn parse_rate(value: &str) -> Option<f64> {
    if let Some((a, b)) = value.split_once('/') {
        let num: f64 = a.parse().ok()?;
        let den: f64 = b.parse().ok()?;
        if den == 0.0 {
            return None;
        }
        Some(num / den)
    } else {
        value.parse().ok()
    }
}

fn extract_storyboard(
    path: &Path,
    duration: Option<f64>,
) -> Result<(Vec<DynamicImage>, Vec<f64>), String> {
    let Some(bin) = find_bin("ffmpeg") else {
        return Err(
            "ffmpeg не найден в PATH. Установите ffmpeg для превью и раскадровки.".to_string(),
        );
    };
    let duration = duration.unwrap_or(0.0).max(0.0);
    let count = STORYBOARD_FRAMES.max(1);
    let mut frames = Vec::new();
    let mut timestamps = Vec::new();
    for i in 0..count {
        let ts = if duration > 0.0 {
            duration * (i as f64 + 0.5) / count as f64
        } else {
            i as f64
        };
        match extract_frame(&bin, path, ts) {
            Ok(img) => {
                frames.push(img);
                timestamps.push(ts);
            }
            Err(err) => {
                if frames.is_empty() {
                    return Err(err);
                }
                break;
            }
        }
    }
    if frames.is_empty() {
        return Err("ffmpeg не извлёк ни одного кадра".to_string());
    }
    Ok((frames, timestamps))
}

fn extract_frame(bin: &Path, path: &Path, timestamp: f64) -> Result<DynamicImage, String> {
    let ss = format!("{timestamp:.3}");
    let scale = format!("scale={PREVIEW_MAX_EDGE}:-2");
    let args = [
        OsStr::new("-nostdin"),
        OsStr::new("-hide_banner"),
        OsStr::new("-loglevel"),
        OsStr::new("error"),
        OsStr::new("-ss"),
        OsStr::new(&ss),
        OsStr::new("-i"),
        path.as_os_str(),
        OsStr::new("-frames:v"),
        OsStr::new("1"),
        OsStr::new("-vf"),
        OsStr::new(&scale),
        OsStr::new("-f"),
        OsStr::new("image2pipe"),
        OsStr::new("-vcodec"),
        OsStr::new("png"),
        OsStr::new("pipe:1"),
    ];
    let png = run_capture(bin, &args, None, default_timeout())?;
    decode_preview_png(&png)
}

fn decode_preview_png(png: &[u8]) -> Result<DynamicImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(png))
        .with_guessed_format()
        .map_err(|e| format!("preview png: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(super::limits::MAX_RASTER_DIM);
    limits.max_image_height = Some(super::limits::MAX_RASTER_DIM);
    limits.max_alloc = Some(super::limits::MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader.decode().map_err(|e| format!("preview decode: {e}"))
}

/// Minimal ISO BMFF `ftyp` box so sniff tests do not need a real movie.
pub fn synth_mp4_header() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&24u32.to_be_bytes());
    out.extend_from_slice(b"ftyp");
    out.extend_from_slice(b"isom");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"isom");
    out.extend_from_slice(b"mp41");
    out
}

pub fn synth_mkv_header() -> Vec<u8> {
    vec![0x1A, 0x45, 0xDF, 0xA3, 0x01, 0x00, 0x00, 0x00]
}
