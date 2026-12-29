//! In-process MP3 / FLAC metadata, tags, duration, and cover art.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use super::limits::{MAX_AUDIO_META_BYTES, MAX_COVER_BYTES};
use super::sniff::MediaKind;

#[derive(Debug, Clone, Default)]
pub struct AudioTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    pub track: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AudioInfo {
    pub kind: MediaKind,
    pub file_size: u64,
    pub duration_secs: Option<f64>,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    pub tags: AudioTags,
    pub cover: Option<Vec<u8>>,
}

impl AudioInfo {
    pub fn duration_label(&self) -> String {
        match self.duration_secs {
            Some(secs) if secs.is_finite() && secs >= 0.0 => format_duration(secs),
            _ => "--:--".to_string(),
        }
    }
}

pub fn format_duration(secs: f64) -> String {
    let total = secs.round().max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn probe_audio_path(path: &Path, kind: MediaKind) -> Result<AudioInfo, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("audio metadata: {e}"))?;
    let file_size = meta.len();
    let mut file = File::open(path).map_err(|e| format!("open audio: {e}"))?;
    let to_read = file_size.min(MAX_AUDIO_META_BYTES) as usize;
    let mut buf = vec![0u8; to_read];
    let n = file
        .read(&mut buf)
        .map_err(|e| format!("read audio: {e}"))?;
    buf.truncate(n);
    probe_audio_bytes(&buf, kind, file_size)
}

pub fn probe_audio_bytes(
    bytes: &[u8],
    kind: MediaKind,
    file_size: u64,
) -> Result<AudioInfo, String> {
    match kind {
        MediaKind::AudioFlac => parse_flac(bytes, file_size),
        MediaKind::AudioMp3 => parse_mp3(bytes, file_size),
        _ => Err("not an audio kind".to_string()),
    }
}

fn parse_flac(bytes: &[u8], file_size: u64) -> Result<AudioInfo, String> {
    if !bytes.starts_with(b"fLaC") {
        return Err("not a FLAC stream".to_string());
    }
    let mut info = AudioInfo {
        kind: MediaKind::AudioFlac,
        file_size,
        duration_secs: None,
        bitrate_kbps: None,
        sample_rate: None,
        channels: None,
        tags: AudioTags::default(),
        cover: None,
    };
    let mut i = 4usize;
    while i + 4 <= bytes.len() {
        let header = bytes[i];
        let last = header & 0x80 != 0;
        let block_type = header & 0x7F;
        let len = u32::from_be_bytes([0, bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
        i += 4;
        if i + len > bytes.len() {
            break;
        }
        let block = &bytes[i..i + len];
        match block_type {
            0 if block.len() >= 18 => {
                let sample_rate = (u32::from(block[10]) << 12)
                    | (u32::from(block[11]) << 4)
                    | (u32::from(block[12]) >> 4);
                let channels = ((block[12] >> 1) & 0x07) + 1;
                let total_samples = ((u64::from(block[13] & 0x0F)) << 32)
                    | (u64::from(block[14]) << 24)
                    | (u64::from(block[15]) << 16)
                    | (u64::from(block[16]) << 8)
                    | u64::from(block[17]);
                info.sample_rate = Some(sample_rate);
                info.channels = Some(channels);
                if sample_rate > 0 && total_samples > 0 {
                    info.duration_secs = Some(total_samples as f64 / f64::from(sample_rate));
                }
            }
            4 => parse_vorbis_comment(block, &mut info.tags),
            6 => {
                if let Some(cover) = parse_flac_picture(block) {
                    info.cover = Some(cover);
                }
            }
            _ => {}
        }
        i += len;
        if last {
            break;
        }
    }
    if let Some(dur) = info.duration_secs
        && dur > 0.0
        && file_size > 0
    {
        info.bitrate_kbps = Some(((file_size as f64 * 8.0) / dur / 1000.0).round() as u32);
    }
    Ok(info)
}

fn parse_vorbis_comment(block: &[u8], tags: &mut AudioTags) {
    if block.len() < 8 {
        return;
    }
    let vendor_len = u32::from_le_bytes(block[0..4].try_into().unwrap_or([0; 4])) as usize;
    let mut i = 4 + vendor_len;
    if i + 4 > block.len() {
        return;
    }
    let count = u32::from_le_bytes(block[i..i + 4].try_into().unwrap_or([0; 4])) as usize;
    i += 4;
    for _ in 0..count.min(256) {
        if i + 4 > block.len() {
            break;
        }
        let len = u32::from_le_bytes(block[i..i + 4].try_into().unwrap_or([0; 4])) as usize;
        i += 4;
        if i + len > block.len() {
            break;
        }
        if let Ok(entry) = std::str::from_utf8(&block[i..i + len])
            && let Some((k, v)) = entry.split_once('=')
        {
            assign_tag(tags, k, v);
        }
        i += len;
    }
}

fn parse_flac_picture(block: &[u8]) -> Option<Vec<u8>> {
    if block.len() < 32 {
        return None;
    }
    let mut i = 4; // picture type
    let mime_len = u32::from_be_bytes(block[i..i + 4].try_into().ok()?) as usize;
    i += 4 + mime_len;
    if i + 4 > block.len() {
        return None;
    }
    let desc_len = u32::from_be_bytes(block[i..i + 4].try_into().ok()?) as usize;
    i += 4 + desc_len;
    i += 16; // width, height, depth, colors
    if i + 4 > block.len() {
        return None;
    }
    let data_len = u32::from_be_bytes(block[i..i + 4].try_into().ok()?) as usize;
    i += 4;
    if data_len == 0 || data_len > MAX_COVER_BYTES || i + data_len > block.len() {
        return None;
    }
    Some(block[i..i + data_len].to_vec())
}

fn parse_mp3(bytes: &[u8], file_size: u64) -> Result<AudioInfo, String> {
    let mut info = AudioInfo {
        kind: MediaKind::AudioMp3,
        file_size,
        duration_secs: None,
        bitrate_kbps: None,
        sample_rate: None,
        channels: None,
        tags: AudioTags::default(),
        cover: None,
    };
    let mut offset = 0usize;
    if bytes.starts_with(b"ID3") && bytes.len() >= 10 {
        let ver = bytes[3];
        let flags = bytes[5];
        let size = syncsafe(&bytes[6..10]) as usize;
        let end = (10 + size).min(bytes.len());
        parse_id3v2(&bytes[10..end], ver, flags, &mut info);
        offset = 10 + size;
        if flags & 0x10 != 0 {
            offset = offset.saturating_add(10);
        }
    }
    if offset < bytes.len()
        && let Some(frame) = find_mp3_frame(&bytes[offset..])
    {
        info.bitrate_kbps = Some(frame.bitrate_kbps);
        info.sample_rate = Some(frame.sample_rate);
        info.channels = Some(frame.channels);
        let audio_bytes = file_size.saturating_sub(offset as u64);
        if frame.bitrate_kbps > 0 {
            info.duration_secs =
                Some((audio_bytes as f64 * 8.0) / (f64::from(frame.bitrate_kbps) * 1000.0));
        }
        if let Some(xing) = parse_xing(&bytes[offset..], &frame) {
            info.duration_secs = Some(xing);
        }
    }
    if info.tags.title.is_none() && file_size >= 128 {
        // ID3v1 lives in the last 128 bytes; only available when the snapshot contains them.
        if bytes.len() as u64 == file_size && bytes.len() >= 128 {
            parse_id3v1(&bytes[bytes.len() - 128..], &mut info.tags);
        }
    }
    Ok(info)
}

struct Mp3Frame {
    bitrate_kbps: u32,
    sample_rate: u32,
    channels: u8,
    version: u8, // 1 = MPEG1, 2 = MPEG2/2.5
    layer: u8,
}

fn find_mp3_frame(bytes: &[u8]) -> Option<Mp3Frame> {
    let mut i = 0usize;
    while i + 4 <= bytes.len() {
        if bytes[i] == 0xFF
            && (bytes[i + 1] & 0xE0) == 0xE0
            && let Some(frame) = parse_mp3_header(&bytes[i..i + 4])
        {
            return Some(frame);
        }
        i += 1;
        if i > 8192 {
            break;
        }
    }
    None
}

fn parse_mp3_header(h: &[u8]) -> Option<Mp3Frame> {
    let ver_bits = (h[1] >> 3) & 0x03;
    let layer_bits = (h[1] >> 1) & 0x03;
    let bitrate_idx = (h[2] >> 4) & 0x0F;
    let sr_idx = (h[2] >> 2) & 0x03;
    let channel_mode = (h[3] >> 6) & 0x03;
    if ver_bits == 1 || layer_bits == 0 || bitrate_idx == 0 || bitrate_idx == 15 || sr_idx == 3 {
        return None;
    }
    let version = if ver_bits == 3 { 1 } else { 2 };
    let layer = 4 - layer_bits;
    let bitrate_kbps = mp3_bitrate(version, layer, bitrate_idx)?;
    let sample_rate = mp3_sample_rate(ver_bits, sr_idx)?;
    let channels = if channel_mode == 3 { 1 } else { 2 };
    Some(Mp3Frame {
        bitrate_kbps,
        sample_rate,
        channels,
        version,
        layer,
    })
}

fn mp3_bitrate(version: u8, layer: u8, idx: u8) -> Option<u32> {
    const V1_L1: [u32; 16] = [
        0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 0,
    ];
    const V1_L2: [u32; 16] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 0,
    ];
    const V1_L3: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const V2_L1: [u32; 16] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256, 0,
    ];
    const V2_L23: [u32; 16] = [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ];
    let table = match (version, layer) {
        (1, 1) => V1_L1,
        (1, 2) => V1_L2,
        (1, 3) => V1_L3,
        (_, 1) => V2_L1,
        _ => V2_L23,
    };
    let v = table[idx as usize];
    if v == 0 { None } else { Some(v) }
}

fn mp3_sample_rate(ver_bits: u8, idx: u8) -> Option<u32> {
    let table = match ver_bits {
        3 => [44100, 48000, 32000],
        2 => [22050, 24000, 16000],
        0 => [11025, 12000, 8000],
        _ => return None,
    };
    Some(table[idx as usize])
}

fn parse_xing(bytes: &[u8], frame: &Mp3Frame) -> Option<f64> {
    // Xing/Info header sits after the side information.
    let side = if frame.version == 1 {
        if frame.channels == 1 { 17 } else { 32 }
    } else if frame.channels == 1 {
        9
    } else {
        17
    };
    let start = 4 + side;
    if start + 12 > bytes.len() {
        return None;
    }
    let tag = &bytes[start..start + 4];
    if tag != b"Xing" && tag != b"Info" {
        return None;
    }
    let flags = u32::from_be_bytes(bytes[start + 4..start + 8].try_into().ok()?);
    if flags & 0x1 == 0 {
        return None;
    }
    let frames = u32::from_be_bytes(bytes[start + 8..start + 12].try_into().ok()?);
    let samples_per_frame = if frame.layer == 1 {
        384.0
    } else if frame.version == 1 {
        1152.0
    } else {
        576.0
    };
    if frame.sample_rate == 0 {
        return None;
    }
    Some(f64::from(frames) * samples_per_frame / f64::from(frame.sample_rate))
}

fn parse_id3v2(body: &[u8], ver: u8, _flags: u8, info: &mut AudioInfo) {
    let mut i = 0usize;
    while i + 10 <= body.len() {
        let id = &body[i..i + 4];
        if id.iter().all(|&b| b == 0) {
            break;
        }
        let size = if ver >= 4 {
            syncsafe(&body[i + 4..i + 8]) as usize
        } else {
            u32::from_be_bytes(body[i + 4..i + 8].try_into().unwrap_or([0; 4])) as usize
        };
        i += 10;
        if size == 0 || i + size > body.len() {
            break;
        }
        let frame = &body[i..i + size];
        match id {
            b"TIT2" => info.tags.title = decode_id3_text(frame),
            b"TPE1" => info.tags.artist = decode_id3_text(frame),
            b"TALB" => info.tags.album = decode_id3_text(frame),
            b"TYER" | b"TDRC" => info.tags.year = decode_id3_text(frame),
            b"TRCK" => info.tags.track = decode_id3_text(frame),
            b"TCON" => info.tags.genre = decode_id3_text(frame),
            b"COMM" => info.tags.comment = decode_id3_comment(frame),
            b"APIC" => {
                if info.cover.is_none() {
                    info.cover = decode_apic(frame);
                }
            }
            _ => {}
        }
        i += size;
    }
}

fn decode_id3_text(frame: &[u8]) -> Option<String> {
    if frame.is_empty() {
        return None;
    }
    let enc = frame[0];
    let data = &frame[1..];
    let text = match enc {
        0 => data.iter().map(|&b| b as char).collect::<String>(),
        1 | 2 => decode_utf16(data),
        3 => String::from_utf8_lossy(data).into_owned(),
        _ => String::from_utf8_lossy(data).into_owned(),
    };
    let trimmed = text.trim_matches('\0').trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn decode_id3_comment(frame: &[u8]) -> Option<String> {
    if frame.len() < 5 {
        return None;
    }
    // encoding + language(3) + description + text
    let enc = frame[0];
    let rest = &frame[4..];
    let text_bytes = skip_comment_desc(rest, enc);
    let fake = {
        let mut v = vec![enc];
        v.extend_from_slice(text_bytes);
        v
    };
    decode_id3_text(&fake)
}

fn skip_comment_desc(rest: &[u8], enc: u8) -> &[u8] {
    if enc == 1 || enc == 2 {
        let mut i = 0;
        while i + 1 < rest.len() {
            if rest[i] == 0 && rest[i + 1] == 0 {
                return &rest[i + 2..];
            }
            i += 2;
        }
        rest
    } else if let Some(pos) = rest.iter().position(|&b| b == 0) {
        &rest[pos + 1..]
    } else {
        rest
    }
}

fn decode_apic(frame: &[u8]) -> Option<Vec<u8>> {
    if frame.len() < 4 {
        return None;
    }
    let enc = frame[0];
    let mut i = 1usize;
    while i < frame.len() && frame[i] != 0 {
        i += 1;
    }
    i += 1; // mime terminator
    if i >= frame.len() {
        return None;
    }
    i += 1; // picture type
    if enc == 1 || enc == 2 {
        while i + 1 < frame.len() {
            if frame[i] == 0 && frame[i + 1] == 0 {
                i += 2;
                break;
            }
            i += 2;
        }
    } else {
        while i < frame.len() && frame[i] != 0 {
            i += 1;
        }
        i += 1;
    }
    if i >= frame.len() {
        return None;
    }
    let data = &frame[i..];
    if data.is_empty() || data.len() > MAX_COVER_BYTES {
        return None;
    }
    Some(data.to_vec())
}

fn decode_utf16(data: &[u8]) -> String {
    let mut bytes = data;
    let mut le = true;
    if bytes.starts_with(&[0xFF, 0xFE]) {
        le = true;
        bytes = &bytes[2..];
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        le = false;
        bytes = &bytes[2..];
    }
    let mut u16s = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let v = if le {
            u16::from_le_bytes([bytes[i], bytes[i + 1]])
        } else {
            u16::from_be_bytes([bytes[i], bytes[i + 1]])
        };
        if v == 0 {
            break;
        }
        u16s.push(v);
        i += 2;
    }
    String::from_utf16_lossy(&u16s)
}

fn parse_id3v1(tag: &[u8], tags: &mut AudioTags) {
    if !tag.starts_with(b"TAG") {
        return;
    }
    let take = |range: std::ops::Range<usize>| {
        String::from_utf8_lossy(&tag[range])
            .trim_matches('\0')
            .trim()
            .to_string()
    };
    let title = take(3..33);
    let artist = take(33..63);
    let album = take(63..93);
    let year = take(93..97);
    if tags.title.is_none() && !title.is_empty() {
        tags.title = Some(title);
    }
    if tags.artist.is_none() && !artist.is_empty() {
        tags.artist = Some(artist);
    }
    if tags.album.is_none() && !album.is_empty() {
        tags.album = Some(album);
    }
    if tags.year.is_none() && !year.is_empty() {
        tags.year = Some(year);
    }
}

fn assign_tag(tags: &mut AudioTags, key: &str, value: &str) {
    let v = value.trim();
    if v.is_empty() {
        return;
    }
    match key.to_ascii_uppercase().as_str() {
        "TITLE" => tags.title = Some(v.to_string()),
        "ARTIST" => tags.artist = Some(v.to_string()),
        "ALBUM" => tags.album = Some(v.to_string()),
        "DATE" | "YEAR" => tags.year = Some(v.to_string()),
        "TRACKNUMBER" | "TRACK" => tags.track = Some(v.to_string()),
        "GENRE" => tags.genre = Some(v.to_string()),
        "COMMENT" | "DESCRIPTION" => tags.comment = Some(v.to_string()),
        _ => {}
    }
}

fn syncsafe(b: &[u8]) -> u32 {
    if b.len() < 4 {
        return 0;
    }
    (u32::from(b[0] & 0x7F) << 21)
        | (u32::from(b[1] & 0x7F) << 14)
        | (u32::from(b[2] & 0x7F) << 7)
        | u32::from(b[3] & 0x7F)
}

/// Build a tiny ID3v2.3 + dummy frame blob for tests.
pub fn synth_mp3_with_id3(title: &str, artist: &str) -> Vec<u8> {
    fn text_frame(id: &[u8; 4], text: &str) -> Vec<u8> {
        let mut payload = vec![3u8];
        payload.extend_from_slice(text.as_bytes());
        let mut frame = Vec::new();
        frame.extend_from_slice(id);
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&payload);
        frame
    }
    let mut frames = Vec::new();
    frames.extend(text_frame(b"TIT2", title));
    frames.extend(text_frame(b"TPE1", artist));
    let size = frames.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"ID3");
    out.extend_from_slice(&[3, 0, 0]);
    out.push(((size >> 21) & 0x7F) as u8);
    out.push(((size >> 14) & 0x7F) as u8);
    out.push(((size >> 7) & 0x7F) as u8);
    out.push((size & 0x7F) as u8);
    out.extend(frames);
    // MPEG1 Layer III, 128 kbps, 44100 Hz, stereo frame header + padding
    out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
    out.extend(std::iter::repeat(0u8).take(417 - 4));
    out
}

/// Minimal FLAC STREAMINFO + vorbis comment for tests.
pub fn synth_flac(title: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"fLaC");
    // STREAMINFO, last=0, length=34
    out.push(0x00);
    out.extend_from_slice(&[0, 0, 34]);
    let mut streaminfo = vec![0u8; 34];
    // sample rate 44100 = 0x0AC44, packed into bytes 10..13
    let sample_rate: u32 = 44100;
    let channels: u8 = 2;
    let bits: u8 = 16;
    let total_samples: u64 = 44100 * 3;
    streaminfo[10] = (sample_rate >> 12) as u8;
    streaminfo[11] = (sample_rate >> 4) as u8;
    streaminfo[12] =
        (((sample_rate & 0x0F) as u8) << 4) | (((channels - 1) & 0x07) << 1) | ((bits - 1) >> 4);
    streaminfo[13] = (((bits - 1) & 0x0F) << 4) | (((total_samples >> 32) as u8) & 0x0F);
    streaminfo[14] = ((total_samples >> 24) & 0xFF) as u8;
    streaminfo[15] = ((total_samples >> 16) & 0xFF) as u8;
    streaminfo[16] = ((total_samples >> 8) & 0xFF) as u8;
    streaminfo[17] = (total_samples & 0xFF) as u8;
    out.extend(streaminfo);

    let vendor = b"peek";
    let comment = format!("TITLE={title}");
    let mut vc = Vec::new();
    vc.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    vc.extend_from_slice(vendor);
    vc.extend_from_slice(&1u32.to_le_bytes());
    vc.extend_from_slice(&(comment.len() as u32).to_le_bytes());
    vc.extend_from_slice(comment.as_bytes());
    out.push(0x80 | 4); // last metadata, vorbis comment
    let len = vc.len() as u32;
    out.push(((len >> 16) & 0xFF) as u8);
    out.push(((len >> 8) & 0xFF) as u8);
    out.push((len & 0xFF) as u8);
    out.extend(vc);
    out
}
