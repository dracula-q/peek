use ratatui::layout::Size;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::highlight::highlight_code;
use crate::theme::Theme;

use super::images::{ImageEntry, ImageManager};
use super::parser::{
    CalloutKind, InlineSpan, ListMarker, MdBlock, ParsedMarkdown, TableAlign,
};

pub const READABLE_MAX_WIDTH: usize = 92;
const MAX_INLINE_IMAGE_ROWS: u16 = 18;

#[derive(Debug, Clone)]
pub struct RenderedLine {
    pub line: Line<'static>,
    pub plain: String,
    pub image_idx: Option<usize>,
    pub link_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImageSlot {
    pub image_idx: usize,
    pub start_line: usize,
    pub target_size: Size,
    pub x_offset: u16,
}

#[derive(Debug, Clone)]
pub struct LayoutResult {
    pub lines: Vec<RenderedLine>,
    pub heading_lines: Vec<usize>,
    pub image_slots: Vec<ImageSlot>,
    pub code_block_ranges: Vec<(usize, usize, usize)>,
}

impl LayoutResult {
    pub fn empty() -> Self {
        Self {
            lines: Vec::new(),
            heading_lines: Vec::new(),
            image_slots: Vec::new(),
            code_block_ranges: Vec::new(),
        }
    }
}

pub fn build_layout(
    doc: &ParsedMarkdown,
    images: &ImageManager,
    viewport_width: usize,
    full_width: bool,
    theme: &Theme,
) -> LayoutResult {
    let avail = viewport_width.max(20);
    let content_width = if full_width {
        avail.saturating_sub(2).max(20)
    } else {
        avail.saturating_sub(2).clamp(20, READABLE_MAX_WIDTH)
    };
    let left_pad = if full_width {
        1
    } else {
        avail.saturating_sub(content_width) / 2
    };
    let pad_str = " ".repeat(left_pad);

    let mut lines: Vec<RenderedLine> = Vec::new();
    let mut heading_lines: Vec<usize> = vec![0; doc.toc.len()];
    let mut image_slots: Vec<ImageSlot> = Vec::new();
    let mut code_block_ranges: Vec<(usize, usize, usize)> = Vec::new();

    let push_blank = |lines: &mut Vec<RenderedLine>| {
        if lines.last().is_some_and(|l| !l.plain.is_empty() || l.image_idx.is_some()) {
            lines.push(RenderedLine {
                line: Line::default(),
                plain: String::new(),
                image_idx: None,
                link_url: None,
            });
        }
    };

    for block in &doc.blocks {
        match block {
            MdBlock::Heading {
                level,
                spans,
                toc_idx,
            } => {
                if !lines.is_empty() {
                    push_blank(&mut lines);
                }
                let start_line = lines.len();
                if *toc_idx < heading_lines.len() {
                    heading_lines[*toc_idx] = start_line;
                }

                let color = theme.heading_color(*level);
                let base_style = Style::default()
                    .fg(color)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD);

                let prefix = match level {
                    1 => "▌ ",
                    2 => "▍ ",
                    3 => "### ",
                    4 => "#### ",
                    5 => "##### ",
                    _ => "###### ",
                };

                let wrapped = wrap_inline_spans(
                    spans,
                    content_width.saturating_sub(prefix.width()).max(10),
                    base_style,
                    theme,
                );
                for (i, (wspans, plain, link)) in wrapped.into_iter().enumerate() {
                    let mut row_spans = vec![Span::raw(pad_str.clone())];
                    if i == 0 {
                        row_spans.push(Span::styled(prefix.to_string(), base_style));
                    } else {
                        row_spans.push(Span::raw(" ".repeat(prefix.width())));
                    }
                    row_spans.extend(wspans);
                    lines.push(RenderedLine {
                        line: Line::from(row_spans),
                        plain,
                        image_idx: None,
                        link_url: link,
                    });
                }

                if *level == 1 {
                    let rule = "━".repeat(content_width);
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled(rule, Style::default().fg(color).bg(theme.bg)),
                        ]),
                        plain: String::new(),
                        image_idx: None,
                        link_url: None,
                    });
                } else if *level == 2 {
                    let rule = "─".repeat(content_width);
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled(rule, Style::default().fg(theme.border).bg(theme.bg)),
                        ]),
                        plain: String::new(),
                        image_idx: None,
                        link_url: None,
                    });
                }
                push_blank(&mut lines);
            }

            MdBlock::Paragraph { spans } => {
                let wrapped = wrap_inline_spans(spans, content_width, theme.base_style(), theme);
                for (wspans, plain, link) in wrapped {
                    let mut row_spans = vec![Span::raw(pad_str.clone())];
                    row_spans.extend(wspans);
                    lines.push(RenderedLine {
                        line: Line::from(row_spans),
                        plain,
                        image_idx: None,
                        link_url: link,
                    });
                }
                push_blank(&mut lines);
            }

            MdBlock::ListItem {
                depth,
                marker,
                spans,
            } => {
                let indent = "  ".repeat(*depth);
                let (bullet_text, bullet_style) = match marker {
                    ListMarker::Bullet => {
                        let glyph = match depth % 3 {
                            0 => "• ",
                            1 => "◦ ",
                            _ => "▪ ",
                        };
                        (
                            glyph.to_string(),
                            Style::default().fg(theme.accent).bg(theme.bg),
                        )
                    }
                    ListMarker::Ordered(n) => (
                        format!("{n}. "),
                        Style::default()
                            .fg(theme.accent)
                            .bg(theme.bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    ListMarker::Task(true) => (
                        "☑ ".to_string(),
                        Style::default()
                            .fg(theme.success)
                            .bg(theme.bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    ListMarker::Task(false) => (
                        "☐ ".to_string(),
                        Style::default().fg(theme.muted).bg(theme.bg),
                    ),
                };

                let prefix_w = indent.width() + bullet_text.width();
                let item_base = if matches!(marker, ListMarker::Task(true)) {
                    Style::default().fg(theme.muted).bg(theme.bg)
                } else {
                    theme.base_style()
                };
                let wrapped = wrap_inline_spans(
                    spans,
                    content_width.saturating_sub(prefix_w).max(10),
                    item_base,
                    theme,
                );
                let cont_indent = " ".repeat(prefix_w);
                for (i, (wspans, plain, link)) in wrapped.into_iter().enumerate() {
                    let mut row_spans = vec![Span::raw(pad_str.clone())];
                    if i == 0 {
                        row_spans.push(Span::raw(indent.clone()));
                        row_spans.push(Span::styled(bullet_text.clone(), bullet_style));
                    } else {
                        row_spans.push(Span::raw(cont_indent.clone()));
                    }
                    row_spans.extend(wspans);
                    lines.push(RenderedLine {
                        line: Line::from(row_spans),
                        plain,
                        image_idx: None,
                        link_url: link,
                    });
                }
            }

            MdBlock::BlockQuote {
                callout,
                paragraphs,
            } => {
                push_blank(&mut lines);
                let (bar_color, bg_color) = match callout {
                    Some(CalloutKind::Note) => (theme.info, theme.surface_alt),
                    Some(CalloutKind::Tip) => (theme.tip, theme.surface_alt),
                    Some(CalloutKind::Important) => (theme.important, theme.surface_alt),
                    Some(CalloutKind::Warning) => (theme.warning, theme.surface_alt),
                    Some(CalloutKind::Caution) => (theme.error, theme.surface_alt),
                    None => (theme.quote_bar, theme.bg),
                };

                if let Some(kind) = callout {
                    let header_text = format!("{} {}", kind.icon(), kind.title());
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled("┃ ", Style::default().fg(bar_color).bg(bg_color)),
                            Span::styled(
                                header_text.clone(),
                                Style::default()
                                    .fg(bar_color)
                                    .bg(bg_color)
                                    .add_modifier(Modifier::BOLD),
                            ),
                        ]),
                        plain: header_text,
                        image_idx: None,
                        link_url: None,
                    });
                }

                let q_width = content_width.saturating_sub(3).max(10);
                let base_q_style = Style::default()
                    .fg(if callout.is_some() { theme.fg } else { theme.muted })
                    .bg(bg_color)
                    .add_modifier(if callout.is_some() {
                        Modifier::empty()
                    } else {
                        Modifier::ITALIC
                    });

                for (p_idx, para) in paragraphs.iter().enumerate() {
                    if p_idx > 0 {
                        lines.push(RenderedLine {
                            line: Line::from(vec![
                                Span::raw(pad_str.clone()),
                                Span::styled("┃ ", Style::default().fg(bar_color).bg(bg_color)),
                            ]),
                            plain: String::new(),
                            image_idx: None,
                            link_url: None,
                        });
                    }
                    let wrapped = wrap_inline_spans(para, q_width, base_q_style, theme);
                    for (wspans, plain, link) in wrapped {
                        let mut row_spans = vec![
                            Span::raw(pad_str.clone()),
                            Span::styled("┃ ", Style::default().fg(bar_color).bg(bg_color)),
                        ];
                        row_spans.extend(wspans);
                        lines.push(RenderedLine {
                            line: Line::from(row_spans),
                            plain,
                            image_idx: None,
                            link_url: link,
                        });
                    }
                }
                push_blank(&mut lines);
            }

            MdBlock::Table {
                alignments,
                headers,
                rows,
            } => {
                push_blank(&mut lines);
                render_table_lines(
                    alignments,
                    headers,
                    rows,
                    content_width,
                    &pad_str,
                    theme,
                    &mut lines,
                );
                push_blank(&mut lines);
            }

            MdBlock::CodeBlock { block_idx } => {
                push_blank(&mut lines);
                let start_line = lines.len();
                let data = &doc.code_blocks[*block_idx];
                let lang_badge = if data.lang.trim().is_empty() {
                    "text".to_string()
                } else {
                    data.lang.trim().to_string()
                };

                let code_bg = theme.code_block_bg;
                let border_st = Style::default().fg(theme.border).bg(code_bg);
                let inner_w = content_width.saturating_sub(2).max(10);

                // Header bar with language badge + copy hint
                let left_label = format!(" {} ", lang_badge);
                let right_hint = " [y] copy ";
                let dashes = inner_w.saturating_sub(left_label.width() + right_hint.width());
                lines.push(RenderedLine {
                    line: Line::from(vec![
                        Span::raw(pad_str.clone()),
                        Span::styled("╭", border_st),
                        Span::styled(
                            left_label,
                            Style::default()
                                .fg(theme.accent)
                                .bg(code_bg)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled("─".repeat(dashes), border_st),
                        Span::styled(right_hint, Style::default().fg(theme.muted).bg(code_bg)),
                        Span::styled("╮", border_st),
                    ]),
                    plain: lang_badge,
                    image_idx: None,
                    link_url: None,
                });

                let highlighted =
                    highlight_code(&data.code, &data.lang, theme.name.is_light(), code_bg);
                let num_lines = highlighted.len().max(1);
                let gutter_w = num_lines.to_string().len().max(2);
                let code_inner_w = inner_w.saturating_sub(gutter_w + 4).max(8);

                for (idx, hl_spans) in highlighted.into_iter().enumerate() {
                    let raw_plain: String = hl_spans.iter().map(|(_, t)| t.as_str()).collect();
                    let mut row_spans = vec![
                        Span::raw(pad_str.clone()),
                        Span::styled("│ ", border_st),
                        Span::styled(
                            format!("{:>width$} ", idx + 1, width = gutter_w),
                            Style::default().fg(theme.muted).bg(code_bg),
                        ),
                    ];
                    let mut used = 0usize;
                    for (st, txt) in hl_spans {
                        let w = txt.width();
                        if used + w <= code_inner_w {
                            row_spans.push(Span::styled(txt, st));
                            used += w;
                        } else {
                            let rem = code_inner_w.saturating_sub(used);
                            if rem > 0 {
                                let clipped = truncate_display(&txt, rem);
                                used += clipped.width();
                                row_spans.push(Span::styled(clipped, st));
                            }
                            break;
                        }
                    }
                    let trailing = code_inner_w.saturating_sub(used);
                    if trailing > 0 {
                        row_spans.push(Span::styled(" ".repeat(trailing), Style::default().bg(code_bg)));
                    }
                    row_spans.push(Span::styled(" │", border_st));

                    lines.push(RenderedLine {
                        line: Line::from(row_spans),
                        plain: raw_plain,
                        image_idx: None,
                        link_url: None,
                    });
                }

                lines.push(RenderedLine {
                    line: Line::from(vec![
                        Span::raw(pad_str.clone()),
                        Span::styled(format!("╰{}╯", "─".repeat(inner_w)), border_st),
                    ]),
                    plain: String::new(),
                    image_idx: None,
                    link_url: None,
                });

                let end_line = lines.len().saturating_sub(1);
                code_block_ranges.push((*block_idx, start_line, end_line));
                push_blank(&mut lines);
            }

            MdBlock::Image { image_idx } => {
                push_blank(&mut lines);
                let img_ref = &doc.images[*image_idx];
                let max_cols = content_width.min(u16::MAX as usize) as u16;

                if let Some(size) = images.estimate_cell_size(*image_idx, max_cols, MAX_INLINE_IMAGE_ROWS) {
                    let start_line = lines.len();
                    let x_offset = left_pad as u16;
                    image_slots.push(ImageSlot {
                        image_idx: *image_idx,
                        start_line,
                        target_size: size,
                        x_offset,
                    });

                    // Reserve blank lines that SlicedImage will paint directly into
                    for _ in 0..size.height {
                        lines.push(RenderedLine {
                            line: Line::default(),
                            plain: String::new(),
                            image_idx: Some(*image_idx),
                            link_url: None,
                        });
                    }

                    // Caption bar below the rendered pixel image
                    let caption = if img_ref.alt.is_empty() {
                        format!(
                            "🖼  {}  [i] inspect ({})",
                            img_ref.url,
                            images.protocol_label()
                        )
                    } else {
                        format!(
                            "🖼  {} ({})  [i] inspect",
                            img_ref.alt,
                            images.protocol_label()
                        )
                    };
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled(
                                caption.clone(),
                                Style::default()
                                    .fg(theme.muted)
                                    .bg(theme.bg)
                                    .add_modifier(Modifier::ITALIC),
                            ),
                        ]),
                        plain: caption,
                        image_idx: Some(*image_idx),
                        link_url: Some(img_ref.url.clone()),
                    });
                } else {
                    // Graceful fallback box for remote or missing images
                    let label = match images.get(*image_idx) {
                        Some(ImageEntry::Remote { alt, url }) => {
                            let title = if alt.is_empty() { "Remote image" } else { alt };
                            format!("🖼  {title}  ↗ {url}")
                        }
                        Some(ImageEntry::Missing { alt, url, reason, .. }) => {
                            let title = if alt.is_empty() { url } else { alt };
                            format!("🖼  {title}  [{reason}: {url}]")
                        }
                        _ => format!("🖼  {} ({})", img_ref.alt, img_ref.url),
                    };
                    let box_w = content_width.saturating_sub(2).max(10);
                    let border_st = Style::default().fg(theme.border).bg(theme.surface_alt);
                    let clipped = truncate_display(&label, box_w.saturating_sub(2));
                    let fill = box_w.saturating_sub(2 + clipped.width());
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled(format!("┌{}┐", "─".repeat(box_w)), border_st),
                        ]),
                        plain: String::new(),
                        image_idx: Some(*image_idx),
                        link_url: Some(img_ref.url.clone()),
                    });
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled("│ ", border_st),
                            Span::styled(
                                clipped,
                                Style::default().fg(theme.accent).bg(theme.surface_alt),
                            ),
                            Span::styled(
                                format!("{} │", " ".repeat(fill)),
                                border_st,
                            ),
                        ]),
                        plain: label,
                        image_idx: Some(*image_idx),
                        link_url: Some(img_ref.url.clone()),
                    });
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled(format!("└{}┘", "─".repeat(box_w)), border_st),
                        ]),
                        plain: String::new(),
                        image_idx: Some(*image_idx),
                        link_url: Some(img_ref.url.clone()),
                    });
                }
                push_blank(&mut lines);
            }

            MdBlock::Rule => {
                push_blank(&mut lines);
                let rule = "─".repeat(content_width);
                lines.push(RenderedLine {
                    line: Line::from(vec![
                        Span::raw(pad_str.clone()),
                        Span::styled(rule, Style::default().fg(theme.border).bg(theme.bg)),
                    ]),
                    plain: String::new(),
                    image_idx: None,
                    link_url: None,
                });
                push_blank(&mut lines);
            }
        }
    }

    if lines.is_empty() {
        lines.push(RenderedLine {
            line: Line::default(),
            plain: String::new(),
            image_idx: None,
            link_url: None,
        });
    }

    LayoutResult {
        lines,
        heading_lines,
        image_slots,
        code_block_ranges,
    }
}

fn span_style(base: Style, inline: &super::parser::InlineStyle, theme: &Theme) -> Style {
    if inline.code {
        return Style::default()
            .fg(theme.inline_code_fg)
            .bg(theme.inline_code_bg);
    }
    let mut st = base;
    if inline.bold {
        st = st.add_modifier(Modifier::BOLD);
    }
    if inline.italic {
        st = st.add_modifier(Modifier::ITALIC);
    }
    if inline.strikethrough {
        st = st.add_modifier(Modifier::CROSSED_OUT);
    }
    if inline.link_url.is_some() {
        st = st.fg(theme.link).add_modifier(Modifier::UNDERLINED);
    }
    st
}

/// Word-wrap inline spans cleanly into visual lines, preserving styles and tracking links.
pub fn wrap_inline_spans(
    spans: &[InlineSpan],
    max_width: usize,
    base_style: Style,
    theme: &Theme,
) -> Vec<(Vec<Span<'static>>, String, Option<String>)> {
    let max_w = max_width.max(4);
    let mut out: Vec<(Vec<Span<'static>>, String, Option<String>)> = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = Vec::new();
    let mut cur_plain = String::new();
    let mut cur_link: Option<String> = None;
    let mut cur_w = 0usize;

    let flush = |out: &mut Vec<(Vec<Span<'static>>, String, Option<String>)>,
                 cur_spans: &mut Vec<Span<'static>>,
                 cur_plain: &mut String,
                 cur_link: &mut Option<String>,
                 cur_w: &mut usize| {
        out.push((
            std::mem::take(cur_spans),
            std::mem::take(cur_plain),
            cur_link.take(),
        ));
        *cur_w = 0;
    };

    for span in spans {
        let st = span_style(base_style, &span.style, theme);
        let text = if span.style.code {
            format!(" {} ", span.text)
        } else {
            span.text.clone()
        };

        for (seg_idx, seg) in text.split('\n').enumerate() {
            if seg_idx > 0 {
                flush(&mut out, &mut cur_spans, &mut cur_plain, &mut cur_link, &mut cur_w);
            }
            // Split into tokens preserving whitespace
            let mut token = String::new();
            let mut token_is_space = false;
            let mut tokens: Vec<String> = Vec::new();

            for ch in seg.chars() {
                let is_sp = ch.is_whitespace();
                if token.is_empty() {
                    token_is_space = is_sp;
                    token.push(ch);
                } else if is_sp == token_is_space {
                    token.push(ch);
                } else {
                    tokens.push(std::mem::take(&mut token));
                    token_is_space = is_sp;
                    token.push(ch);
                }
            }
            if !token.is_empty() {
                tokens.push(token);
            }

            for tok in tokens {
                let tok_w = tok.width();
                if cur_w == 0 && tok.trim().is_empty() && !span.style.code {
                    continue;
                }
                if cur_w > 0 && cur_w + tok_w > max_w {
                    flush(&mut out, &mut cur_spans, &mut cur_plain, &mut cur_link, &mut cur_w);
                    if tok.trim().is_empty() && !span.style.code {
                        continue;
                    }
                }
                if tok_w > max_w {
                    // Break overly long token across lines by display width
                    let mut chunk = String::new();
                    let mut chunk_w = 0usize;
                    for ch in tok.chars() {
                        let cw = ch.width().unwrap_or(0);
                        if chunk_w + cw > max_w && !chunk.is_empty() {
                            cur_plain.push_str(&chunk);
                            cur_spans.push(Span::styled(std::mem::take(&mut chunk), st));
                            if cur_link.is_none() {
                                cur_link = span.style.link_url.clone();
                            }
                            flush(
                                &mut out,
                                &mut cur_spans,
                                &mut cur_plain,
                                &mut cur_link,
                                &mut cur_w,
                            );
                            chunk_w = 0;
                        }
                        chunk.push(ch);
                        chunk_w += cw;
                    }
                    if !chunk.is_empty() {
                        cur_plain.push_str(&chunk);
                        cur_spans.push(Span::styled(chunk, st));
                        cur_w += chunk_w;
                        if cur_link.is_none() {
                            cur_link = span.style.link_url.clone();
                        }
                    }
                } else {
                    cur_plain.push_str(&tok);
                    cur_spans.push(Span::styled(tok, st));
                    cur_w += tok_w;
                    if cur_link.is_none() {
                        cur_link = span.style.link_url.clone();
                    }
                }
            }
        }
    }

    if !cur_spans.is_empty() || out.is_empty() {
        out.push((cur_spans, cur_plain, cur_link));
    }

    out
}

fn cell_display_width(spans: &[InlineSpan]) -> usize {
    spans
        .iter()
        .map(|s| {
            if s.style.code {
                s.text.width() + 2
            } else {
                s.text.width()
            }
        })
        .sum()
}

fn render_table_lines(
    alignments: &[TableAlign],
    headers: &[Vec<InlineSpan>],
    rows: &[Vec<Vec<InlineSpan>>],
    max_width: usize,
    pad_str: &str,
    theme: &Theme,
    out: &mut Vec<RenderedLine>,
) {
    let ncols = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(1);

    let mut col_widths = vec![3usize; ncols];
    for (c, cell) in headers.iter().enumerate() {
        col_widths[c] = col_widths[c].max(cell_display_width(cell));
    }
    for row in rows {
        for (c, cell) in row.iter().enumerate() {
            if c < ncols {
                col_widths[c] = col_widths[c].max(cell_display_width(cell));
            }
        }
    }

    // Shrink widest columns proportionally to fit within max_width
    let chrome = ncols * 3 + 1;
    let budget = max_width.saturating_sub(chrome).max(ncols * 3);
    while col_widths.iter().sum::<usize>() > budget {
        if let Some((idx, _)) = col_widths
            .iter()
            .enumerate()
            .filter(|&(_, &w)| w > 4)
            .max_by_key(|&(_, &w)| w)
        {
            col_widths[idx] -= 1;
        } else {
            break;
        }
    }

    let border_st = Style::default().fg(theme.border).bg(theme.bg);
    let make_border = |left: &str, mid: &str, right: &str, fill: &str| -> RenderedLine {
        let mut s = String::from(left);
        for (i, &w) in col_widths.iter().enumerate() {
            if i > 0 {
                s.push_str(mid);
            }
            s.push_str(&fill.repeat(w + 2));
        }
        s.push_str(right);
        RenderedLine {
            line: Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(s, border_st),
            ]),
            plain: String::new(),
            image_idx: None,
            link_url: None,
        }
    };

    out.push(make_border("┌", "┬", "┐", "─"));

    let emit_row = |cells: &[Vec<InlineSpan>], is_header: bool, out: &mut Vec<RenderedLine>| {
        let cell_base = if is_header {
            Style::default()
                .fg(theme.accent)
                .bg(theme.surface_alt)
                .add_modifier(Modifier::BOLD)
        } else {
            theme.base_style()
        };
        let row_bg = if is_header {
            theme.surface_alt
        } else {
            theme.bg
        };

        let wrapped_cols: Vec<Vec<(Vec<Span<'static>>, String)>> = (0..ncols)
            .map(|c| {
                let cell = cells.get(c).map(Vec::as_slice).unwrap_or(&[]);
                wrap_inline_spans(cell, col_widths[c], cell_base, theme)
                    .into_iter()
                    .map(|(s, p, _)| (s, p))
                    .collect()
            })
            .collect();
        let row_height = wrapped_cols.iter().map(Vec::len).max().unwrap_or(1);

        for line_i in 0..row_height {
            let mut spans = vec![
                Span::raw(pad_str.to_string()),
                Span::styled("│", Style::default().fg(theme.border).bg(row_bg)),
            ];
            let mut row_plain_parts = Vec::new();
            for c in 0..ncols {
                let w = col_widths[c];
                let align = alignments.get(c).copied().unwrap_or(TableAlign::Left);
                let (cell_spans, cell_plain) = wrapped_cols[c]
                    .get(line_i)
                    .cloned()
                    .unwrap_or_else(|| (Vec::new(), String::new()));
                row_plain_parts.push(cell_plain.clone());
                let used = cell_plain.width().min(w);
                let rem = w.saturating_sub(used);
                let (lpad, rpad) = match align {
                    TableAlign::Left => (0, rem),
                    TableAlign::Right => (rem, 0),
                    TableAlign::Center => (rem / 2, rem - rem / 2),
                };
                spans.push(Span::styled(
                    " ".repeat(1 + lpad),
                    Style::default().bg(row_bg),
                ));
                spans.extend(cell_spans);
                spans.push(Span::styled(
                    " ".repeat(1 + rpad),
                    Style::default().bg(row_bg),
                ));
                spans.push(Span::styled(
                    "│",
                    Style::default().fg(theme.border).bg(row_bg),
                ));
            }
            out.push(RenderedLine {
                line: Line::from(spans),
                plain: row_plain_parts.join(" "),
                image_idx: None,
                link_url: None,
            });
        }
    };

    if !headers.is_empty() {
        emit_row(headers, true, out);
        out.push(make_border("╞", "╪", "╡", "═"));
    }

    for (r_idx, row) in rows.iter().enumerate() {
        if r_idx > 0 {
            out.push(make_border("├", "┼", "┤", "─"));
        }
        emit_row(row, false, out);
    }

    out.push(make_border("└", "┴", "┘", "─"));
}

pub fn truncate_display(s: &str, max_w: usize) -> String {
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if w + cw > max_w {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out
}
