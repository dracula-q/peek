use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::{Rgba, RgbaImage};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;

use peek::theme::Theme;
use peek::viewers::image::media::audio::{probe_audio_bytes, synth_flac, synth_mp3_with_id3};
use peek::viewers::image::media::gif::encode_gif;
use peek::viewers::image::media::sniff::{
    MediaKind, is_extended_media_path, kind_from_path, looks_like_svg, sniff_media_bytes,
};
use peek::viewers::image::media::svg::{render_svg, sanitize_svg};
use peek::viewers::image::media::svg_raster::rasterize_svg_subset;
use peek::viewers::image::media::video::{parse_ffprobe_json, synth_mkv_header, synth_mp4_header};
use peek::viewers::image::media::{commands, decode_gif};
use peek::viewers::image::{ImageViewer, ZoomMode};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn buf_str(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn project_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn animated_gif_bytes() -> Vec<u8> {
    let red = RgbaImage::from_pixel(12, 8, Rgba([255, 0, 0, 255]));
    let green = RgbaImage::from_pixel(12, 8, Rgba([0, 255, 0, 255]));
    encode_gif(&[(red, 80), (green, 80)]).expect("encode gif")
}

#[test]
fn sniff_paths_and_magic_for_media_kinds() {
    assert_eq!(
        kind_from_path(std::path::Path::new("clip.MP4")),
        Some(MediaKind::VideoMp4)
    );
    assert_eq!(
        kind_from_path(std::path::Path::new("movie.mkv")),
        Some(MediaKind::VideoMkv)
    );
    assert_eq!(
        kind_from_path(std::path::Path::new("song.mp3")),
        Some(MediaKind::AudioMp3)
    );
    assert_eq!(
        kind_from_path(std::path::Path::new("album.flac")),
        Some(MediaKind::AudioFlac)
    );
    assert_eq!(
        kind_from_path(std::path::Path::new("icon.svg")),
        Some(MediaKind::Svg)
    );
    assert!(is_extended_media_path(std::path::Path::new("a.svg")));
    assert!(!is_extended_media_path(std::path::Path::new("a.png")));

    assert_eq!(sniff_media_bytes(b"GIF89a...."), Some(MediaKind::Gif));
    assert_eq!(
        sniff_media_bytes(&synth_mp4_header()),
        Some(MediaKind::VideoMp4)
    );
    assert_eq!(
        sniff_media_bytes(&synth_mkv_header()),
        Some(MediaKind::VideoMkv)
    );
    assert_eq!(sniff_media_bytes(b"fLaCxxxx"), Some(MediaKind::AudioFlac));
    assert_eq!(sniff_media_bytes(b"ID3xxxx"), Some(MediaKind::AudioMp3));
    assert!(looks_like_svg(
        br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"></svg>"#
    ));
}

#[test]
fn svg_sanitizer_strips_script_and_remote_href() {
    let dirty = r#"<svg><script>alert(1)</script><a href="https://evil.example/x"><rect width="1" height="1"/></a></svg>"#;
    let clean = sanitize_svg(dirty);
    assert!(!clean.to_ascii_lowercase().contains("<script"));
    assert!(!clean.contains("https://evil.example"));
    assert!(clean.contains("<rect"));
}

#[test]
fn builtin_svg_raster_draws_shapes() {
    let svg = std::fs::read_to_string(project_root().join("examples/role-media/icon.svg"))
        .expect("read svg fixture");
    let img = rasterize_svg_subset(&svg).expect("raster svg");
    assert_eq!(img.width(), 160);
    assert_eq!(img.height(), 80);
    let bg = img.get_pixel(2, 2);
    assert_eq!(bg.0[0], 0x1e);
    let rect = img.get_pixel(20, 20);
    assert!(rect.0[2] > 180, "blue rect should paint, got {rect:?}");
}

#[test]
fn svg_render_and_image_viewer_load() {
    let path = project_root().join("examples/role-media/icon.svg");
    let bytes = std::fs::read(&path).expect("svg bytes");
    let rendered = render_svg(&bytes).expect("render svg");
    assert!(rendered.image.width() > 0);
    assert!(rendered.image.height() > 0);

    let mut viewer = ImageViewer::from_file(&path, Picker::halfblocks());
    assert!(viewer.is_loaded());
    assert_eq!(viewer.format_label(), "SVG");
    assert_eq!(viewer.media_kind(), MediaKind::Svg);
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("backend");
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .expect("render svg viewer");
    let screen = buf_str(&terminal);
    assert!(screen.contains("SVG") || screen.contains("svg"));
}

#[test]
fn gif_animation_decodes_multiple_frames_and_pauses() {
    let bytes = animated_gif_bytes();
    let anim = decode_gif(&bytes).expect("decode gif");
    assert!(anim.frames.len() >= 2);
    assert_eq!(anim.width, 12);
    assert_eq!(anim.height, 8);

    let mut viewer = ImageViewer::from_bytes(&bytes, Picker::halfblocks());
    assert!(viewer.is_loaded());
    assert_eq!(viewer.format_label(), "GIF");
    assert_eq!(viewer.zoom, ZoomMode::Fit);

    let theme = Theme::kitty();
    let action = viewer.handle_key(key(KeyCode::Char(' ')), &theme);
    match action {
        peek::viewers::ViewerAction::Status(msg) => {
            assert!(msg.contains("pause") || msg.contains("GIF"));
        }
        other => panic!("expected pause status, got {other:?}"),
    }

    let mut terminal = Terminal::new(TestBackend::new(60, 16)).expect("backend");
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .expect("render gif");
}

#[test]
fn mp3_id3_tags_and_duration_are_parsed() {
    let bytes = synth_mp3_with_id3("Night Drive", "Peek");
    let info = probe_audio_bytes(&bytes, MediaKind::AudioMp3, bytes.len() as u64).expect("mp3");
    assert_eq!(info.tags.title.as_deref(), Some("Night Drive"));
    assert_eq!(info.tags.artist.as_deref(), Some("Peek"));
    assert_eq!(info.sample_rate, Some(44100));
    assert!(info.duration_secs.unwrap_or(0.0) > 0.0);

    let mut viewer = ImageViewer::from_bytes(&bytes, Picker::halfblocks());
    assert!(viewer.is_loaded());
    assert_eq!(viewer.format_label(), "MP3");
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).expect("backend");
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .expect("render mp3");
    let screen = buf_str(&terminal);
    assert!(
        screen.contains("Night Drive") || screen.contains("MP3") || screen.contains("Peek"),
        "audio panel should show tags, got:\n{screen}"
    );
}

#[test]
fn flac_streaminfo_and_vorbis_title() {
    let bytes = synth_flac("Lossless");
    let info = probe_audio_bytes(&bytes, MediaKind::AudioFlac, bytes.len() as u64).expect("flac");
    assert_eq!(info.tags.title.as_deref(), Some("Lossless"));
    assert_eq!(info.sample_rate, Some(44100));
    assert_eq!(info.channels, Some(2));
    let dur = info.duration_secs.expect("duration");
    assert!((dur - 3.0).abs() < 0.01, "expected 3s, got {dur}");

    let viewer = ImageViewer::from_bytes(&bytes, Picker::halfblocks());
    assert_eq!(viewer.format_label(), "FLAC");
    assert!(viewer.is_loaded());
}

#[test]
fn video_without_ffmpeg_still_opens_with_message() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("clip.mp4");
    std::fs::write(&path, synth_mp4_header()).expect("write mp4 stub");
    let mut viewer = ImageViewer::from_file(&path, Picker::halfblocks());
    assert_eq!(viewer.format_label(), "MP4");
    assert!(viewer.is_loaded());
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(90, 22)).expect("backend");
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .expect("render mp4");
    let screen = buf_str(&terminal);
    assert!(
        screen.contains("MP4") || screen.contains("ffmpeg") || screen.contains("ffprobe"),
        "video view should mention format or missing helper, got:\n{screen}"
    );
    viewer.shutdown();
}

#[test]
fn ffprobe_json_parser_reads_duration_and_codec() {
    let json = br#"{
        "streams": [
            {"codec_type":"video","codec_name":"h264","width":1280,"height":720,"avg_frame_rate":"30/1"},
            {"codec_type":"audio","codec_name":"aac"}
        ],
        "format": {"format_name":"mov,mp4","duration":"12.5","bit_rate":"800000"}
    }"#;
    let info = parse_ffprobe_json(json).expect("parse");
    assert_eq!(info.width, Some(1280));
    assert_eq!(info.height, Some(720));
    assert_eq!(info.codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.duration_secs, Some(12.5));
    assert_eq!(info.bitrate_kbps, Some(800));
}

#[test]
fn classic_png_viewer_still_loads_banner() {
    let png_path = project_root().join("examples/banner.png");
    let viewer = ImageViewer::from_file(&png_path, Picker::halfblocks());
    assert!(viewer.is_loaded());
    assert_eq!(viewer.format_label(), "PNG");
    assert_eq!(viewer.dimensions(), (720, 240));
}

#[test]
fn media_commands_are_exported_for_palette() {
    let cmds = commands();
    assert!(cmds.iter().any(|c| c.id == "media.play_pause"));
    assert!(cmds.iter().any(|c| c.keys == "Space"));
}

#[test]
fn oversized_svg_is_rejected() {
    let mut huge = String::from("<svg xmlns='http://www.w3.org/2000/svg'>");
    huge.push_str(&"<!-- pad -->".repeat(500_000));
    huge.push_str("</svg>");
    let err = render_svg(huge.as_bytes()).expect_err("limit");
    assert!(err.contains("limit"));
}

#[test]
fn shutdown_is_idempotent() {
    let mut viewer = ImageViewer::from_bytes(&animated_gif_bytes(), Picker::halfblocks());
    viewer.shutdown();
    viewer.shutdown();
    viewer.tick();
}
