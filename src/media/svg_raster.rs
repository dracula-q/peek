//! Built-in SVG subset rasterizer: shapes, paths, groups, transforms, solid fills.

use std::collections::HashMap;

use image::{Rgba, RgbaImage};

use super::limits::MAX_SVG_RASTER_DIM;

#[derive(Clone, Copy, Debug)]
struct Matrix {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Matrix {
    fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    fn mul(self, o: Self) -> Self {
        Self {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }

    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct Paint {
    color: Rgba<u8>,
    none: bool,
}

impl Paint {
    fn black() -> Self {
        Self {
            color: Rgba([0, 0, 0, 255]),
            none: false,
        }
    }
    fn none() -> Self {
        Self {
            color: Rgba([0, 0, 0, 0]),
            none: true,
        }
    }
}

#[derive(Clone, Debug)]
struct Style {
    fill: Paint,
    stroke: Paint,
    stroke_width: f32,
    opacity: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fill: Paint::black(),
            stroke: Paint::none(),
            stroke_width: 1.0,
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
struct Node {
    name: String,
    attrs: HashMap<String, String>,
    children: Vec<Node>,
    text: String,
}

pub fn rasterize_svg_subset(svg: &str) -> Result<RgbaImage, String> {
    let root = parse_xml(svg)?;
    let svg_node = find_svg(&root).ok_or_else(|| "no <svg> root".to_string())?;

    let (vb_x, vb_y, vb_w, vb_h) = view_box(svg_node);
    let mut width = attr_len(svg_node, "width").unwrap_or(vb_w).max(1.0);
    let mut height = attr_len(svg_node, "height").unwrap_or(vb_h).max(1.0);
    if width > MAX_SVG_RASTER_DIM as f32 || height > MAX_SVG_RASTER_DIM as f32 {
        let scale = (MAX_SVG_RASTER_DIM as f32 / width).min(MAX_SVG_RASTER_DIM as f32 / height);
        width = (width * scale).max(1.0);
        height = (height * scale).max(1.0);
    }
    let w = width.round().clamp(1.0, MAX_SVG_RASTER_DIM as f32) as u32;
    let h = height.round().clamp(1.0, MAX_SVG_RASTER_DIM as f32) as u32;
    let mut img = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 0]));

    let sx = w as f32 / vb_w.max(0.001);
    let sy = h as f32 / vb_h.max(0.001);
    let view = Matrix {
        a: sx,
        b: 0.0,
        c: 0.0,
        d: sy,
        e: -vb_x * sx,
        f: -vb_y * sy,
    };

    let mut style = Style::default();
    apply_style_attrs(&mut style, &svg_node.attrs);
    draw_node(&mut img, svg_node, view, &style);
    Ok(img)
}

fn find_svg(node: &Node) -> Option<&Node> {
    if node.name == "svg" {
        return Some(node);
    }
    for child in &node.children {
        if let Some(found) = find_svg(child) {
            return Some(found);
        }
    }
    None
}

fn view_box(svg: &Node) -> (f32, f32, f32, f32) {
    if let Some(vb) = svg.attrs.get("viewbox") {
        let nums = parse_number_list(vb);
        if nums.len() >= 4 && nums[2] > 0.0 && nums[3] > 0.0 {
            return (nums[0], nums[1], nums[2], nums[3]);
        }
    }
    let w = attr_len(svg, "width").unwrap_or(300.0);
    let h = attr_len(svg, "height").unwrap_or(150.0);
    (0.0, 0.0, w.max(1.0), h.max(1.0))
}

fn draw_node(img: &mut RgbaImage, node: &Node, ctm: Matrix, parent: &Style) {
    let name = node.name.as_str();
    if matches!(
        name,
        "defs" | "clippath" | "mask" | "style" | "title" | "desc" | "metadata" | "script"
    ) {
        return;
    }

    let mut style = parent.clone();
    apply_style_attrs(&mut style, &node.attrs);
    let local = parse_transform(
        node.attrs
            .get("transform")
            .map(String::as_str)
            .unwrap_or(""),
    );
    let ctm = ctm.mul(local);

    match name {
        "svg" | "g" | "a" | "symbol" => {
            for child in &node.children {
                draw_node(img, child, ctm, &style);
            }
        }
        "rect" => {
            let x = attr_f(node, "x").unwrap_or(0.0);
            let y = attr_f(node, "y").unwrap_or(0.0);
            let w = attr_len(node, "width").unwrap_or(0.0);
            let h = attr_len(node, "height").unwrap_or(0.0);
            if w > 0.0 && h > 0.0 {
                let pts = vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
                fill_and_stroke(img, &pts, true, ctm, &style);
            }
        }
        "circle" => {
            let cx = attr_f(node, "cx").unwrap_or(0.0);
            let cy = attr_f(node, "cy").unwrap_or(0.0);
            let r = attr_len(node, "r").unwrap_or(0.0);
            if r > 0.0 {
                let pts = ellipse_points(cx, cy, r, r);
                fill_and_stroke(img, &pts, true, ctm, &style);
            }
        }
        "ellipse" => {
            let cx = attr_f(node, "cx").unwrap_or(0.0);
            let cy = attr_f(node, "cy").unwrap_or(0.0);
            let rx = attr_len(node, "rx").unwrap_or(0.0);
            let ry = attr_len(node, "ry").unwrap_or(0.0);
            if rx > 0.0 && ry > 0.0 {
                let pts = ellipse_points(cx, cy, rx, ry);
                fill_and_stroke(img, &pts, true, ctm, &style);
            }
        }
        "line" => {
            let x1 = attr_f(node, "x1").unwrap_or(0.0);
            let y1 = attr_f(node, "y1").unwrap_or(0.0);
            let x2 = attr_f(node, "x2").unwrap_or(0.0);
            let y2 = attr_f(node, "y2").unwrap_or(0.0);
            let mut stroke = style.clone();
            if stroke.stroke.none {
                stroke.stroke = Paint::black();
            }
            stroke.fill = Paint::none();
            fill_and_stroke(img, &[(x1, y1), (x2, y2)], false, ctm, &stroke);
        }
        "polyline" | "polygon" => {
            if let Some(points) = node.attrs.get("points") {
                let nums = parse_number_list(points);
                let mut pts = Vec::new();
                let mut i = 0;
                while i + 1 < nums.len() {
                    pts.push((nums[i], nums[i + 1]));
                    i += 2;
                }
                if pts.len() >= 2 {
                    fill_and_stroke(img, &pts, name == "polygon", ctm, &style);
                }
            }
        }
        "path" => {
            if let Some(d) = node.attrs.get("d") {
                for (pts, closed) in parse_path(d) {
                    if pts.len() >= 2 {
                        fill_and_stroke(img, &pts, closed, ctm, &style);
                    }
                }
            }
        }
        "text" | "tspan" => {
            // Built-in renderer has no font engine; skip glyphs rather than executing anything.
            for child in &node.children {
                draw_node(img, child, ctm, &style);
            }
        }
        _ => {
            for child in &node.children {
                draw_node(img, child, ctm, &style);
            }
        }
    }
}

fn fill_and_stroke(
    img: &mut RgbaImage,
    pts: &[(f32, f32)],
    closed: bool,
    ctm: Matrix,
    style: &Style,
) {
    let mapped: Vec<(f32, f32)> = pts.iter().map(|(x, y)| ctm.apply(*x, *y)).collect();
    if closed && !style.fill.none {
        let mut color = style.fill.color;
        color.0[3] = ((color.0[3] as f32) * style.opacity)
            .round()
            .clamp(0.0, 255.0) as u8;
        fill_polygon(img, &mapped, color);
    }
    if !style.stroke.none && style.stroke_width > 0.0 {
        let mut color = style.stroke.color;
        color.0[3] = ((color.0[3] as f32) * style.opacity)
            .round()
            .clamp(0.0, 255.0) as u8;
        let width = (style.stroke_width * ((ctm.a.abs() + ctm.d.abs()) * 0.5)).max(1.0);
        stroke_polyline(img, &mapped, closed, width, color);
    }
}

fn ellipse_points(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<(f32, f32)> {
    let n = 48;
    (0..n)
        .map(|i| {
            let t = (i as f32) * std::f32::consts::TAU / (n as f32);
            (cx + rx * t.cos(), cy + ry * t.sin())
        })
        .collect()
}

fn fill_polygon(img: &mut RgbaImage, pts: &[(f32, f32)], color: Rgba<u8>) {
    if pts.len() < 3 {
        return;
    }
    let h = img.height() as i32;
    let w = img.width() as i32;
    let mut min_y = h;
    let mut max_y = 0;
    for (_, y) in pts {
        min_y = min_y.min(y.floor() as i32);
        max_y = max_y.max(y.ceil() as i32);
    }
    min_y = min_y.clamp(0, h - 1);
    max_y = max_y.clamp(0, h - 1);
    for y in min_y..=max_y {
        let scan = y as f32 + 0.5;
        let mut xs = Vec::new();
        for i in 0..pts.len() {
            let (x1, y1) = pts[i];
            let (x2, y2) = pts[(i + 1) % pts.len()];
            if (y1 <= scan && y2 > scan) || (y2 <= scan && y1 > scan) {
                let t = (scan - y1) / (y2 - y1);
                xs.push(x1 + t * (x2 - x1));
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut i = 0;
        while i + 1 < xs.len() {
            let mut x0 = xs[i].round() as i32;
            let mut x1 = xs[i + 1].round() as i32;
            if x0 > x1 {
                std::mem::swap(&mut x0, &mut x1);
            }
            x0 = x0.clamp(0, w - 1);
            x1 = x1.clamp(0, w - 1);
            for x in x0..=x1 {
                blend(img, x as u32, y as u32, color);
            }
            i += 2;
        }
    }
}

fn stroke_polyline(
    img: &mut RgbaImage,
    pts: &[(f32, f32)],
    closed: bool,
    width: f32,
    color: Rgba<u8>,
) {
    if pts.len() < 2 {
        return;
    }
    let r = (width * 0.5).max(0.5);
    let last = if closed { pts.len() } else { pts.len() - 1 };
    for i in 0..last {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[(i + 1) % pts.len()];
        stroke_line(img, x1, y1, x2, y2, r, color);
    }
}

fn stroke_line(
    img: &mut RgbaImage,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    radius: f32,
    color: Rgba<u8>,
) {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let steps = len.ceil() as i32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        stamp(img, x1 + dx * t, y1 + dy * t, radius, color);
    }
}

fn stamp(img: &mut RgbaImage, cx: f32, cy: f32, radius: f32, color: Rgba<u8>) {
    let r = radius.ceil() as i32;
    let w = img.width() as i32;
    let h = img.height() as i32;
    for y in (cy as i32 - r)..=(cy as i32 + r) {
        for x in (cx as i32 - r)..=(cx as i32 + r) {
            if x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if dx * dx + dy * dy <= radius * radius {
                blend(img, x as u32, y as u32, color);
            }
        }
    }
}

fn blend(img: &mut RgbaImage, x: u32, y: u32, src: Rgba<u8>) {
    let dst = img.get_pixel_mut(x, y);
    let sa = src.0[3] as f32 / 255.0;
    if sa <= 0.0 {
        return;
    }
    if sa >= 0.999 {
        *dst = src;
        return;
    }
    let da = dst.0[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    for c in 0..3 {
        let s = src.0[c] as f32 / 255.0;
        let d = dst.0[c] as f32 / 255.0;
        let o = if out_a > 0.0 {
            (s * sa + d * da * (1.0 - sa)) / out_a
        } else {
            0.0
        };
        dst.0[c] = (o * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    dst.0[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

fn apply_style_attrs(style: &mut Style, attrs: &HashMap<String, String>) {
    if let Some(v) = attrs.get("fill") {
        style.fill = parse_paint(v);
    }
    if let Some(v) = attrs.get("stroke") {
        style.stroke = parse_paint(v);
    }
    if let Some(v) = attrs.get("stroke-width") {
        style.stroke_width = parse_len(v).unwrap_or(style.stroke_width);
    }
    if let Some(v) = attrs.get("opacity") {
        style.opacity *= v.parse::<f32>().unwrap_or(1.0).clamp(0.0, 1.0);
    }
    if let Some(v) = attrs.get("fill-opacity") {
        style.fill.color.0[3] = ((style.fill.color.0[3] as f32)
            * v.parse::<f32>().unwrap_or(1.0).clamp(0.0, 1.0))
            as u8;
    }
    if let Some(css) = attrs.get("style") {
        for part in css.split(';') {
            let mut kv = part.splitn(2, ':');
            let Some(k) = kv.next() else { continue };
            let Some(val) = kv.next() else { continue };
            let key = k.trim().to_ascii_lowercase();
            let val = val.trim();
            match key.as_str() {
                "fill" => style.fill = parse_paint(val),
                "stroke" => style.stroke = parse_paint(val),
                "stroke-width" => {
                    style.stroke_width = parse_len(val).unwrap_or(style.stroke_width);
                }
                "opacity" => {
                    style.opacity *= val.parse::<f32>().unwrap_or(1.0).clamp(0.0, 1.0);
                }
                _ => {}
            }
        }
    }
}

fn parse_paint(value: &str) -> Paint {
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("transparent") {
        return Paint::none();
    }
    if let Some(c) = parse_color(v) {
        return Paint {
            color: c,
            none: false,
        };
    }
    Paint::black()
}

fn parse_color(value: &str) -> Option<Rgba<u8>> {
    let v = value.trim();
    if let Some(hex) = v.strip_prefix('#') {
        return parse_hex(hex);
    }
    let lower = v.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let nums = parse_number_list(inner);
        if nums.len() >= 3 {
            return Some(Rgba([
                nums[0].clamp(0.0, 255.0) as u8,
                nums[1].clamp(0.0, 255.0) as u8,
                nums[2].clamp(0.0, 255.0) as u8,
                255,
            ]));
        }
    }
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let nums = parse_number_list(inner);
        if nums.len() >= 4 {
            let a = if nums[3] <= 1.0 {
                (nums[3] * 255.0).round() as u8
            } else {
                nums[3].clamp(0.0, 255.0) as u8
            };
            return Some(Rgba([
                nums[0].clamp(0.0, 255.0) as u8,
                nums[1].clamp(0.0, 255.0) as u8,
                nums[2].clamp(0.0, 255.0) as u8,
                a,
            ]));
        }
    }
    named_color(&lower)
}

fn parse_hex(hex: &str) -> Option<Rgba<u8>> {
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()?;
            Some(Rgba([r, g, b, 255]))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Rgba([r, g, b, 255]))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Rgba([r, g, b, a]))
        }
        _ => None,
    }
}

fn named_color(name: &str) -> Option<Rgba<u8>> {
    let rgb = match name {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "cyan" | "aqua" => [0, 255, 255],
        "magenta" | "fuchsia" => [255, 0, 255],
        "gray" | "grey" => [128, 128, 128],
        "orange" => [255, 165, 0],
        "purple" => [128, 0, 128],
        "navy" => [0, 0, 128],
        "teal" => [0, 128, 128],
        "lime" => [0, 255, 0],
        "maroon" => [128, 0, 0],
        "olive" => [128, 128, 0],
        "silver" => [192, 192, 192],
        "pink" => [255, 192, 203],
        "brown" => [165, 42, 42],
        _ => return None,
    };
    Some(Rgba([rgb[0], rgb[1], rgb[2], 255]))
}

fn parse_transform(value: &str) -> Matrix {
    let mut m = Matrix::identity();
    let mut rest = value.trim();
    while !rest.is_empty() {
        let Some(open) = rest.find('(') else { break };
        let name = rest[..open].trim().to_ascii_lowercase();
        let Some(close) = rest[open + 1..].find(')') else {
            break;
        };
        let args = parse_number_list(&rest[open + 1..open + 1 + close]);
        let next = Matrix::identity();
        let applied = match name.as_str() {
            "translate" => Matrix {
                e: *args.first().unwrap_or(&0.0),
                f: *args.get(1).unwrap_or(&0.0),
                ..next
            },
            "scale" => {
                let sx = *args.first().unwrap_or(&1.0);
                let sy = *args.get(1).unwrap_or(&sx);
                Matrix {
                    a: sx,
                    d: sy,
                    ..next
                }
            }
            "rotate" => {
                let angle = args.first().copied().unwrap_or(0.0).to_radians();
                let (s, c) = angle.sin_cos();
                let rot = Matrix {
                    a: c,
                    b: s,
                    c: -s,
                    d: c,
                    e: 0.0,
                    f: 0.0,
                };
                if args.len() >= 3 {
                    let cx = args[1];
                    let cy = args[2];
                    let t1 = Matrix {
                        e: cx,
                        f: cy,
                        ..Matrix::identity()
                    };
                    let t0 = Matrix {
                        e: -cx,
                        f: -cy,
                        ..Matrix::identity()
                    };
                    t1.mul(rot).mul(t0)
                } else {
                    rot
                }
            }
            "matrix" if args.len() >= 6 => Matrix {
                a: args[0],
                b: args[1],
                c: args[2],
                d: args[3],
                e: args[4],
                f: args[5],
            },
            "skewx" => {
                let t = args.first().copied().unwrap_or(0.0).to_radians().tan();
                Matrix { c: t, ..next }
            }
            "skewy" => {
                let t = args.first().copied().unwrap_or(0.0).to_radians().tan();
                Matrix { b: t, ..next }
            }
            _ => Matrix::identity(),
        };
        m = m.mul(applied);
        rest = rest[open + 1 + close + 1..]
            .trim_start_matches(|c: char| c == ',' || c.is_whitespace());
    }
    m
}

fn parse_path(d: &str) -> Vec<(Vec<(f32, f32)>, bool)> {
    let tokens = tokenize_path(d);
    let mut i = 0usize;
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut start = (0.0f32, 0.0f32);
    let mut current: Vec<(f32, f32)> = Vec::new();
    let mut out = Vec::new();
    let mut last_cmd = 'M';
    let mut last_cubic: Option<(f32, f32)> = None;
    let mut last_quad: Option<(f32, f32)> = None;

    let flush =
        |current: &mut Vec<(f32, f32)>, out: &mut Vec<(Vec<(f32, f32)>, bool)>, closed: bool| {
            if current.len() >= 2 {
                out.push((std::mem::take(current), closed));
            } else {
                current.clear();
            }
        };

    while i < tokens.len() {
        let cmd = match &tokens[i] {
            PathTok::Cmd(c) => {
                i += 1;
                *c
            }
            PathTok::Num(_) => last_cmd,
        };
        let rel = cmd.is_ascii_lowercase();
        let c = cmd.to_ascii_uppercase();
        last_cmd = cmd;
        match c {
            'M' => {
                flush(&mut current, &mut out, false);
                let Some((x, y)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                cx = x;
                cy = y;
                start = (cx, cy);
                current.push((cx, cy));
                last_cmd = if rel { 'l' } else { 'L' };
                last_cubic = None;
                last_quad = None;
            }
            'L' => {
                let Some((x, y)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                cx = x;
                cy = y;
                current.push((cx, cy));
                last_cubic = None;
                last_quad = None;
            }
            'H' => {
                let Some(x) = read_num(&tokens, &mut i) else {
                    break;
                };
                cx = if rel { cx + x } else { x };
                current.push((cx, cy));
                last_cubic = None;
                last_quad = None;
            }
            'V' => {
                let Some(y) = read_num(&tokens, &mut i) else {
                    break;
                };
                cy = if rel { cy + y } else { y };
                current.push((cx, cy));
                last_cubic = None;
                last_quad = None;
            }
            'C' => {
                let Some((x1, y1)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                let Some((x2, y2)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                let Some((x, y)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                flatten_cubic(&mut current, cx, cy, x1, y1, x2, y2, x, y);
                last_cubic = Some((x2, y2));
                last_quad = None;
                cx = x;
                cy = y;
            }
            'S' => {
                let Some((x2, y2)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                let Some((x, y)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                let (x1, y1) = if let Some((px, py)) = last_cubic {
                    (2.0 * cx - px, 2.0 * cy - py)
                } else {
                    (cx, cy)
                };
                flatten_cubic(&mut current, cx, cy, x1, y1, x2, y2, x, y);
                last_cubic = Some((x2, y2));
                last_quad = None;
                cx = x;
                cy = y;
            }
            'Q' => {
                let Some((x1, y1)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                let Some((x, y)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                flatten_quad(&mut current, cx, cy, x1, y1, x, y);
                last_quad = Some((x1, y1));
                last_cubic = None;
                cx = x;
                cy = y;
            }
            'T' => {
                let Some((x, y)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                let (x1, y1) = if let Some((px, py)) = last_quad {
                    (2.0 * cx - px, 2.0 * cy - py)
                } else {
                    (cx, cy)
                };
                flatten_quad(&mut current, cx, cy, x1, y1, x, y);
                last_quad = Some((x1, y1));
                last_cubic = None;
                cx = x;
                cy = y;
            }
            'A' => {
                let _rx = read_num(&tokens, &mut i).unwrap_or(0.0);
                let _ry = read_num(&tokens, &mut i).unwrap_or(0.0);
                let _rot = read_num(&tokens, &mut i).unwrap_or(0.0);
                let _large = read_num(&tokens, &mut i).unwrap_or(0.0);
                let _sweep = read_num(&tokens, &mut i).unwrap_or(0.0);
                let Some((x, y)) = read_xy(&tokens, &mut i, cx, cy, rel) else {
                    break;
                };
                current.push((x, y));
                cx = x;
                cy = y;
                last_cubic = None;
                last_quad = None;
            }
            'Z' => {
                current.push(start);
                flush(&mut current, &mut out, true);
                cx = start.0;
                cy = start.1;
                last_cubic = None;
                last_quad = None;
            }
            _ => {
                i += 1;
            }
        }
    }
    flush(&mut current, &mut out, false);
    out
}

#[derive(Clone, Debug)]
enum PathTok {
    Cmd(char),
    Num(f32),
}

fn tokenize_path(d: &str) -> Vec<PathTok> {
    let mut out = Vec::new();
    let chars: Vec<char> = d.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_alphabetic() {
            out.push(PathTok::Cmd(c));
            i += 1;
            continue;
        }
        if c.is_whitespace() || c == ',' {
            i += 1;
            continue;
        }
        let start = i;
        if chars[i] == '+' || chars[i] == '-' {
            i += 1;
        }
        while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
            i += 1;
        }
        if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
            i += 1;
            if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                i += 1;
            }
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
        }
        if i == start {
            i += 1;
            continue;
        }
        let s: String = chars[start..i].iter().collect();
        if let Ok(n) = s.parse::<f32>() {
            out.push(PathTok::Num(n));
        }
    }
    out
}

fn read_num(tokens: &[PathTok], i: &mut usize) -> Option<f32> {
    match tokens.get(*i) {
        Some(PathTok::Num(n)) => {
            *i += 1;
            Some(*n)
        }
        _ => None,
    }
}

fn read_xy(tokens: &[PathTok], i: &mut usize, cx: f32, cy: f32, rel: bool) -> Option<(f32, f32)> {
    let x = read_num(tokens, i)?;
    let y = read_num(tokens, i)?;
    if rel {
        Some((cx + x, cy + y))
    } else {
        Some((x, y))
    }
}

fn flatten_cubic(
    out: &mut Vec<(f32, f32)>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    x3: f32,
    y3: f32,
) {
    for i in 1..=12 {
        let t = i as f32 / 12.0;
        let u = 1.0 - t;
        let x = u * u * u * x0 + 3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t * x3;
        let y = u * u * u * y0 + 3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t * y3;
        out.push((x, y));
    }
}

fn flatten_quad(out: &mut Vec<(f32, f32)>, x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32) {
    for i in 1..=10 {
        let t = i as f32 / 10.0;
        let u = 1.0 - t;
        let x = u * u * x0 + 2.0 * u * t * x1 + t * t * x2;
        let y = u * u * y0 + 2.0 * u * t * y1 + t * t * y2;
        out.push((x, y));
    }
}

fn parse_xml(input: &str) -> Result<Node, String> {
    let mut chars = input.chars().peekable();
    let mut root = Node {
        name: "#document".into(),
        attrs: HashMap::new(),
        children: Vec::new(),
        text: String::new(),
    };
    parse_children(&mut chars, &mut root, None)?;
    Ok(root)
}

fn parse_children(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    parent: &mut Node,
    end_name: Option<&str>,
) -> Result<(), String> {
    while let Some(&c) = chars.peek() {
        if c == '<' {
            chars.next();
            match chars.peek().copied() {
                Some('/') => {
                    chars.next();
                    let name = read_name(chars);
                    skip_until_gt(chars);
                    if end_name.is_some_and(|n| n.eq_ignore_ascii_case(&name)) {
                        return Ok(());
                    }
                    return Ok(());
                }
                Some('!') => {
                    skip_markup(chars);
                }
                Some('?') => {
                    skip_until_gt(chars);
                }
                _ => {
                    let name = read_name(chars).to_ascii_lowercase();
                    let name = name.rsplit(':').next().unwrap_or(&name).to_string();
                    let (attrs, self_closing) = read_attrs(chars);
                    let mut node = Node {
                        name,
                        attrs,
                        children: Vec::new(),
                        text: String::new(),
                    };
                    if !self_closing {
                        let end = node.name.clone();
                        parse_children(chars, &mut node, Some(&end))?;
                    }
                    parent.children.push(node);
                }
            }
        } else {
            let mut text = String::new();
            while let Some(&ch) = chars.peek() {
                if ch == '<' {
                    break;
                }
                text.push(ch);
                chars.next();
            }
            parent.text.push_str(&decode_entities(&text));
        }
    }
    Ok(())
}

fn read_name(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut name = String::new();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_alphanumeric() || c == ':' || c == '-' || c == '_' {
            name.push(c);
            chars.next();
        } else {
            break;
        }
    }
    name
}

fn read_attrs(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> (HashMap<String, String>, bool) {
    let mut attrs = HashMap::new();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        match chars.peek().copied() {
            Some('/') => {
                chars.next();
                if chars.peek() == Some(&'>') {
                    chars.next();
                }
                return (attrs, true);
            }
            Some('>') => {
                chars.next();
                return (attrs, false);
            }
            None => return (attrs, true),
            _ => {
                let mut name = read_name(chars).to_ascii_lowercase();
                if let Some(stripped) = name.rsplit(':').next() {
                    // Keep xlink:href as href for simplicity after sanitizer.
                    if name.ends_with(":href") {
                        name = "href".into();
                    } else {
                        name = stripped.to_string();
                    }
                }
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
                let mut value = String::new();
                if chars.peek() == Some(&'=') {
                    chars.next();
                    while chars.peek().is_some_and(|c| c.is_whitespace()) {
                        chars.next();
                    }
                    if let Some(&q) = chars.peek()
                        && (q == '"' || q == '\'')
                    {
                        chars.next();
                        while let Some(ch) = chars.next() {
                            if ch == q {
                                break;
                            }
                            value.push(ch);
                        }
                    } else {
                        while let Some(&ch) = chars.peek() {
                            if ch.is_whitespace() || ch == '>' || ch == '/' {
                                break;
                            }
                            value.push(ch);
                            chars.next();
                        }
                    }
                }
                if !name.is_empty() {
                    attrs.insert(name, decode_entities(&value));
                }
            }
        }
    }
}

fn skip_until_gt(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for c in chars.by_ref() {
        if c == '>' {
            break;
        }
    }
}

fn skip_markup(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    // comments, doctype, cdata
    let mut buf = String::new();
    for c in chars.by_ref() {
        buf.push(c);
        if buf.ends_with("-->") || (buf.starts_with("!DOCTYPE") && c == '>') || buf.ends_with("]]>")
        {
            break;
        }
        if c == '>' && !buf.starts_with("!--") && !buf.starts_with("![CDATA[") {
            break;
        }
    }
}

fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn attr_f(node: &Node, name: &str) -> Option<f32> {
    node.attrs.get(name).and_then(|v| parse_len(v))
}

fn attr_len(node: &Node, name: &str) -> Option<f32> {
    attr_f(node, name)
}

fn parse_len(value: &str) -> Option<f32> {
    let v = value.trim();
    let num: String = v
        .chars()
        .take_while(|c| {
            c.is_ascii_digit() || *c == '.' || *c == '-' || *c == '+' || *c == 'e' || *c == 'E'
        })
        .collect();
    num.parse().ok()
}

fn parse_number_list(value: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in value.chars() {
        if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E' {
            cur.push(c);
        } else if !cur.is_empty() {
            if let Ok(n) = cur.parse::<f32>() {
                out.push(n);
            }
            cur.clear();
        }
    }
    if !cur.is_empty()
        && let Ok(n) = cur.parse::<f32>()
    {
        out.push(n);
    }
    out
}
