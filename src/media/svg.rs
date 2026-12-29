//! SVG sanitizing and rasterization. Scripts and remote references are stripped.
//! Prefers optional `resvg` / `rsvg-convert`, then a built-in subset renderer.

use std::ffi::OsStr;

use image::DynamicImage;

use super::limits::{MAX_SVG_BYTES, MAX_SVG_RASTER_DIM};
use super::svg_raster::rasterize_svg_subset;
use super::tools::{default_timeout, find_bin, run_capture};

#[derive(Debug, Clone)]
pub struct SvgRender {
    pub image: DynamicImage,
    pub backend: &'static str,
    pub note: Option<String>,
}

pub fn render_svg(bytes: &[u8]) -> Result<SvgRender, String> {
    if bytes.len() > MAX_SVG_BYTES {
        return Err(format!("SVG exceeds {} byte limit", MAX_SVG_BYTES));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "SVG is not valid UTF-8".to_string())?;
    let sanitized = sanitize_svg(text);
    let sanitized_bytes = sanitized.as_bytes();

    if let Some(img) = try_resvg(sanitized_bytes) {
        return Ok(SvgRender {
            image: img,
            backend: "resvg",
            note: None,
        });
    }
    if let Some(img) = try_rsvg_convert(sanitized_bytes) {
        return Ok(SvgRender {
            image: img,
            backend: "rsvg-convert",
            note: None,
        });
    }

    match rasterize_svg_subset(&sanitized) {
        Ok(rgba) => Ok(SvgRender {
            image: DynamicImage::ImageRgba8(rgba),
            backend: "builtin",
            note: Some(
                "SVG: встроенный растеризатор (текст/фильтры ограничены). Для полной отрисовки установите resvg или rsvg-convert."
                    .to_string(),
            ),
        }),
        Err(err) => Err(format!(
            "SVG render failed ({err}). Optional tools: resvg, rsvg-convert"
        )),
    }
}

fn try_resvg(svg: &[u8]) -> Option<DynamicImage> {
    let bin = find_bin("resvg")?;
    // resvg CLI reads a file; feed via a temp file to keep argv free of SVG content.
    let tmp = super::tools::TempMediaFile::write(svg, "svg").ok()?;
    let out = super::tools::TempMediaFile::write(&[], "png").ok()?;
    let w = MAX_SVG_RASTER_DIM.to_string();
    let args = [
        OsStr::new("--width"),
        OsStr::new(&w),
        tmp.path.as_os_str(),
        out.path.as_os_str(),
    ];
    run_capture(&bin, &args, None, default_timeout()).ok()?;
    let png = std::fs::read(&out.path).ok()?;
    decode_png_limited(&png)
}

fn try_rsvg_convert(svg: &[u8]) -> Option<DynamicImage> {
    let bin = find_bin("rsvg-convert")?;
    let w = MAX_SVG_RASTER_DIM.to_string();
    let args = [
        OsStr::new("--format"),
        OsStr::new("png"),
        OsStr::new("--width"),
        OsStr::new(&w),
        OsStr::new("--keep-aspect-ratio"),
        OsStr::new("-"),
    ];
    let png = run_capture(&bin, &args, Some(svg), default_timeout()).ok()?;
    decode_png_limited(&png)
}

fn decode_png_limited(png: &[u8]) -> Option<DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(png))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SVG_RASTER_DIM.saturating_mul(2));
    limits.max_image_height = Some(MAX_SVG_RASTER_DIM.saturating_mul(2));
    limits.max_alloc = Some(super::limits::MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader.decode().ok()
}

/// Remove executable and remote content from SVG before any renderer sees it.
pub fn sanitize_svg(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let lower_bytes = lower.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if starts_with_at(lower_bytes, i, b"<script") {
            i = skip_until_close(lower_bytes, i, b"</script>");
            continue;
        }
        if starts_with_at(lower_bytes, i, b"<foreignobject") {
            i = skip_until_close(lower_bytes, i, b"</foreignobject>");
            continue;
        }
        if bytes[i] == b'<' {
            if let Some((tag, next)) = read_tag(input, i) {
                out.push_str(&sanitize_tag(&tag));
                i = next;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn starts_with_at(hay: &[u8], i: usize, needle: &[u8]) -> bool {
    hay.get(i..i + needle.len()) == Some(needle)
}

fn skip_until_close(lower: &[u8], start: usize, close: &[u8]) -> usize {
    let mut i = start + 1;
    while i + close.len() <= lower.len() {
        if &lower[i..i + close.len()] == close {
            return i + close.len();
        }
        i += 1;
    }
    lower.len()
}

fn read_tag(input: &str, start: usize) -> Option<(String, usize)> {
    let rest = input.get(start..)?;
    let end = rest.find('>')?;
    Some((rest[..=end].to_string(), start + end + 1))
}

fn sanitize_tag(tag: &str) -> String {
    let lower = tag.to_ascii_lowercase();
    if lower.starts_with("<!") || lower.starts_with("<?") {
        return tag.to_string();
    }
    let mut out = String::with_capacity(tag.len());
    let chars: Vec<char> = tag.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        // Drop event-handler attributes and javascript:/http(s) hrefs.
        if chars[i].is_whitespace() {
            let attr_start = i;
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let name_start = j;
            while j < chars.len()
                && chars[j] != '='
                && !chars[j].is_whitespace()
                && chars[j] != '>'
                && chars[j] != '/'
            {
                j += 1;
            }
            let name: String = chars[name_start..j]
                .iter()
                .collect::<String>()
                .to_ascii_lowercase();
            let mut k = j;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            if k < chars.len() && chars[k] == '=' {
                k += 1;
                while k < chars.len() && chars[k].is_whitespace() {
                    k += 1;
                }
                let (value, next) = read_attr_value(&chars, k);
                let drop = name.starts_with("on")
                    || ((name == "href" || name == "xlink:href" || name.ends_with(":href"))
                        && is_blocked_url(&value));
                if !drop {
                    out.extend(chars[attr_start..next].iter());
                }
                i = next;
                continue;
            }
            out.extend(chars[attr_start..j].iter());
            i = j;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn read_attr_value(chars: &[char], start: usize) -> (String, usize) {
    if start >= chars.len() {
        return (String::new(), start);
    }
    let quote = chars[start];
    if quote == '"' || quote == '\'' {
        let mut i = start + 1;
        let mut val = String::new();
        while i < chars.len() && chars[i] != quote {
            val.push(chars[i]);
            i += 1;
        }
        if i < chars.len() {
            i += 1;
        }
        (val, i)
    } else {
        let mut i = start;
        let mut val = String::new();
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '>' {
            val.push(chars[i]);
            i += 1;
        }
        (val, i)
    }
}

fn is_blocked_url(value: &str) -> bool {
    let v = value.trim().to_ascii_lowercase();
    v.starts_with("javascript:")
        || v.starts_with("http://")
        || v.starts_with("https://")
        || v.starts_with("data:text/html")
        || v.starts_with("//")
}
