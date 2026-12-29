use std::collections::HashSet;

use ratatui::layout::Size;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::highlight::highlight_code;
use crate::theme::Theme;

use super::diagrams::DiagramCache;
use super::frontmatter::frontmatter_preview_lines;
use super::images::{ImageEntry, ImageManager};
use super::links::{HitKind, HitSpan};
use super::parser::{
    CalloutKind, DiagramKind, InlineSpan, ListMarker, MdBlock, ParsedMarkdown, TableAlign,
};

pub const READABLE_MAX_WIDTH: usize = 92;
const MAX_INLINE_IMAGE_ROWS: u16 = 18;

#[derive(Debug, Clone)]
pub struct RenderedLine {
    pub line: Line<'static>,
    pub plain: String,
    pub image_idx: Option<usize>,
    pub link_url: Option<String>,
    pub hits: Vec<HitSpan>,
}

impl RenderedLine {
    fn blank() -> Self {
        Self {
            line: Line::default(),
            plain: String::new(),
            image_idx: None,
            link_url: None,
            hits: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImageSlot {
    pub image_idx: usize,
    pub start_line: usize,
    pub target_size: Size,
    pub x_offset: u16,
}

#[derive(Debug, Clone)]
pub struct DiagramSlot {
    pub diagram_idx: usize,
    pub start_line: usize,
    pub target_size: Size,
    pub x_offset: u16,
}

#[derive(Debug, Clone)]
pub struct LayoutResult {
    pub lines: Vec<RenderedLine>,
    pub heading_lines: Vec<usize>,
    pub image_slots: Vec<ImageSlot>,
    pub diagram_slots: Vec<DiagramSlot>,
    pub code_block_ranges: Vec<(usize, usize, usize)>,
    pub diagram_ranges: Vec<(usize, usize, usize)>,
}

impl LayoutResult {
    pub fn empty() -> Self {
        Self {
            lines: Vec::new(),
            heading_lines: Vec::new(),
            image_slots: Vec::new(),
            diagram_slots: Vec::new(),
            code_block_ranges: Vec::new(),
            diagram_ranges: Vec::new(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct LayoutOptions<'a> {
    pub collapsed: &'a HashSet<usize>,
    pub frontmatter_collapsed: bool,
    pub diagrams: Option<&'a DiagramCache>,
    pub rendered_diagrams: Option<&'a HashSet<usize>>,
}

impl<'a> LayoutOptions<'a> {
    pub fn basic() -> LayoutOptions<'static> {
        LayoutOptions {
            collapsed: empty_collapsed(),
            frontmatter_collapsed: false,
            diagrams: None,
            rendered_diagrams: None,
        }
    }
}

fn empty_collapsed() -> &'static HashSet<usize> {
    use std::sync::OnceLock;
    static EMPTY: OnceLock<HashSet<usize>> = OnceLock::new();
    EMPTY.get_or_init(HashSet::new)
}

pub fn build_layout(
    doc: &ParsedMarkdown,
    images: &ImageManager,
    viewport_width: usize,
    full_width: bool,
    theme: &Theme,
) -> LayoutResult {
    build_layout_ex(
        doc,
        images,
        viewport_width,
        full_width,
        theme,
        LayoutOptions::basic(),
    )
}

pub fn build_layout_ex(
    doc: &ParsedMarkdown,
    images: &ImageManager,
    viewport_width: usize,
    full_width: bool,
    theme: &Theme,
    opts: LayoutOptions<'_>,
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
    let mut diagram_slots: Vec<DiagramSlot> = Vec::new();
    let mut code_block_ranges: Vec<(usize, usize, usize)> = Vec::new();
    let mut diagram_ranges: Vec<(usize, usize, usize)> = Vec::new();

    let push_blank = |lines: &mut Vec<RenderedLine>| {
        if lines
            .last()
            .is_some_and(|l| !l.plain.is_empty() || l.image_idx.is_some())
        {
            lines.push(RenderedLine::blank());
        }
    };

    if let Some(fm) = &doc.frontmatter {
        let marker = if opts.frontmatter_collapsed {
            "▸"
        } else {
            "▾"
        };
        let header = format!("{marker} YAML frontmatter");
        let header_w = header.width();
        lines.push(RenderedLine {
            line: Line::from(vec![
                Span::raw(pad_str.clone()),
                Span::styled(
                    header.clone(),
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.surface_alt)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            plain: header,
            image_idx: None,
            link_url: None,
            hits: vec![HitSpan {
                col_start: left_pad,
                col_end: left_pad + header_w,
                kind: HitKind::FrontmatterToggle,
            }],
        });
        if !opts.frontmatter_collapsed {
            for raw_line in frontmatter_preview_lines(&fm.raw, 40) {
                let clipped = truncate_display(&raw_line, content_width);
                lines.push(RenderedLine {
                    line: Line::from(vec![
                        Span::raw(pad_str.clone()),
                        Span::styled(
                            clipped.clone(),
                            Style::default().fg(theme.muted).bg(theme.surface_alt),
                        ),
                    ]),
                    plain: clipped,
                    image_idx: None,
                    link_url: None,
                    hits: Vec::new(),
                });
            }
        }
        push_blank(&mut lines);
    }

    let mut skip_below: Option<u8> = None;

    for block in &doc.blocks {
        if let MdBlock::Heading { level, toc_idx, .. } = block {
            if let Some(limit) = skip_below {
                if *level > limit {
                    continue;
                }
                skip_below = None;
            }
            if opts.collapsed.contains(toc_idx) {
                skip_below = Some(*level);
            }
        } else if skip_below.is_some() {
            continue;
        }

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

                let folded = opts.collapsed.contains(toc_idx);
                let fold_mark = if folded { "▸ " } else { "▾ " };
                let prefix_body = match level {
                    1 => "▌ ",
                    2 => "▍ ",
                    3 => "### ",
                    4 => "#### ",
                    5 => "##### ",
                    _ => "###### ",
                };
                let prefix = format!("{fold_mark}{prefix_body}");

                let wrapped = wrap_inline_spans_ex(
                    spans,
                    content_width.saturating_sub(prefix.width()).max(10),
                    base_style,
                    theme,
                );
                for (i, wrapped_line) in wrapped.into_iter().enumerate() {
                    let mut row_spans = vec![Span::raw(pad_str.clone())];
                    let content_col0 = if i == 0 {
                        row_spans.push(Span::styled(prefix.clone(), base_style));
                        left_pad + prefix.width()
                    } else {
                        row_spans.push(Span::raw(" ".repeat(prefix.width())));
                        left_pad + prefix.width()
                    };
                    let mut hits = shift_hits(&wrapped_line.hits, content_col0);
                    if i == 0 {
                        hits.insert(
                            0,
                            HitSpan {
                                col_start: left_pad,
                                col_end: left_pad + fold_mark.width(),
                                kind: HitKind::FoldHeading { toc_idx: *toc_idx },
                            },
                        );
                    }
                    row_spans.extend(wrapped_line.spans);
                    lines.push(RenderedLine {
                        line: Line::from(row_spans),
                        plain: wrapped_line.plain,
                        image_idx: None,
                        link_url: wrapped_line.first_link,
                        hits,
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
                        hits: Vec::new(),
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
                        hits: Vec::new(),
                    });
                }
                push_blank(&mut lines);
            }

            MdBlock::Paragraph { spans } => {
                let wrapped = wrap_inline_spans_ex(spans, content_width, theme.base_style(), theme);
                for wrapped_line in wrapped {
                    let mut row_spans = vec![Span::raw(pad_str.clone())];
                    let hits = shift_hits(&wrapped_line.hits, left_pad);
                    row_spans.extend(wrapped_line.spans);
                    lines.push(RenderedLine {
                        line: Line::from(row_spans),
                        plain: wrapped_line.plain,
                        image_idx: None,
                        link_url: wrapped_line.first_link,
                        hits,
                    });
                }
                push_blank(&mut lines);
            }

            MdBlock::ListItem {
                depth,
                marker,
                spans,
                task_idx,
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
                let wrapped = wrap_inline_spans_ex(
                    spans,
                    content_width.saturating_sub(prefix_w).max(10),
                    item_base,
                    theme,
                );
                let cont_indent = " ".repeat(prefix_w);
                for (i, wrapped_line) in wrapped.into_iter().enumerate() {
                    let mut row_spans = vec![Span::raw(pad_str.clone())];
                    let content_col0 = if i == 0 {
                        row_spans.push(Span::raw(indent.clone()));
                        row_spans.push(Span::styled(bullet_text.clone(), bullet_style));
                        left_pad + prefix_w
                    } else {
                        row_spans.push(Span::raw(cont_indent.clone()));
                        left_pad + prefix_w
                    };
                    let mut hits = shift_hits(&wrapped_line.hits, content_col0);
                    if i == 0
                        && let Some(task_idx) = task_idx
                    {
                        let box_start = left_pad + indent.width();
                        hits.insert(
                            0,
                            HitSpan {
                                col_start: box_start,
                                col_end: box_start + bullet_text.width(),
                                kind: HitKind::Checkbox {
                                    task_idx: *task_idx,
                                },
                            },
                        );
                    }
                    row_spans.extend(wrapped_line.spans);
                    lines.push(RenderedLine {
                        line: Line::from(row_spans),
                        plain: wrapped_line.plain,
                        image_idx: None,
                        link_url: wrapped_line.first_link,
                        hits,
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
                        hits: Vec::new(),
                    });
                }

                let q_width = content_width.saturating_sub(3).max(10);
                let base_q_style = Style::default()
                    .fg(if callout.is_some() {
                        theme.fg
                    } else {
                        theme.muted
                    })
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
                            hits: Vec::new(),
                        });
                    }
                    let wrapped = wrap_inline_spans_ex(para, q_width, base_q_style, theme);
                    for wrapped_line in wrapped {
                        let mut row_spans = vec![
                            Span::raw(pad_str.clone()),
                            Span::styled("┃ ", Style::default().fg(bar_color).bg(bg_color)),
                        ];
                        let hits = shift_hits(&wrapped_line.hits, left_pad + 2);
                        row_spans.extend(wrapped_line.spans);
                        lines.push(RenderedLine {
                            line: Line::from(row_spans),
                            plain: wrapped_line.plain,
                            image_idx: None,
                            link_url: wrapped_line.first_link,
                            hits,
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
                    left_pad,
                    &pad_str,
                    theme,
                    &mut lines,
                );
                push_blank(&mut lines);
            }

            MdBlock::CodeBlock { block_idx } => {
                push_blank(&mut lines);
                let data = &doc.code_blocks[*block_idx];
                if let Some(diag_idx) = data.diagram_idx {
                    render_diagram_block(
                        doc,
                        diag_idx,
                        *block_idx,
                        content_width,
                        left_pad,
                        &pad_str,
                        theme,
                        images,
                        opts.diagrams,
                        opts.rendered_diagrams,
                        &mut lines,
                        &mut diagram_slots,
                        &mut code_block_ranges,
                        &mut diagram_ranges,
                    );
                    push_blank(&mut lines);
                    continue;
                }

                let start_line = lines.len();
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
                let copy_start = left_pad + 1 + left_label.width() + dashes;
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
                    hits: vec![HitSpan {
                        col_start: copy_start,
                        col_end: copy_start + right_hint.width(),
                        kind: HitKind::CopyCode {
                            block_idx: *block_idx,
                        },
                    }],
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
                        row_spans.push(Span::styled(
                            " ".repeat(trailing),
                            Style::default().bg(code_bg),
                        ));
                    }
                    row_spans.push(Span::styled(" │", border_st));

                    lines.push(RenderedLine {
                        line: Line::from(row_spans),
                        plain: raw_plain,
                        image_idx: None,
                        link_url: None,
                        hits: Vec::new(),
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
                    hits: Vec::new(),
                });

                let end_line = lines.len().saturating_sub(1);
                code_block_ranges.push((*block_idx, start_line, end_line));
                push_blank(&mut lines);
            }

            MdBlock::DisplayMath { diagram_idx } => {
                push_blank(&mut lines);
                render_diagram_block(
                    doc,
                    *diagram_idx,
                    usize::MAX,
                    content_width,
                    left_pad,
                    &pad_str,
                    theme,
                    images,
                    opts.diagrams,
                    opts.rendered_diagrams,
                    &mut lines,
                    &mut diagram_slots,
                    &mut code_block_ranges,
                    &mut diagram_ranges,
                );
                push_blank(&mut lines);
            }

            MdBlock::Image { image_idx } => {
                push_blank(&mut lines);
                let img_ref = &doc.images[*image_idx];
                let max_cols = content_width.min(u16::MAX as usize) as u16;

                if let Some(size) =
                    images.estimate_cell_size(*image_idx, max_cols, MAX_INLINE_IMAGE_ROWS)
                {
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
                            hits: Vec::new(),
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
                        hits: Vec::new(),
                    });
                } else {
                    // Graceful fallback box for remote or missing images
                    let label = match images.get(*image_idx) {
                        Some(ImageEntry::Remote { alt, url }) => {
                            let title = if alt.is_empty() { "Remote image" } else { alt };
                            format!("🖼  {title}  ↗ {url}")
                        }
                        Some(ImageEntry::Missing {
                            alt, url, reason, ..
                        }) => {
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
                        hits: Vec::new(),
                    });
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled("│ ", border_st),
                            Span::styled(
                                clipped,
                                Style::default().fg(theme.accent).bg(theme.surface_alt),
                            ),
                            Span::styled(format!("{} │", " ".repeat(fill)), border_st),
                        ]),
                        plain: label,
                        image_idx: Some(*image_idx),
                        link_url: Some(img_ref.url.clone()),
                        hits: Vec::new(),
                    });
                    lines.push(RenderedLine {
                        line: Line::from(vec![
                            Span::raw(pad_str.clone()),
                            Span::styled(format!("└{}┘", "─".repeat(box_w)), border_st),
                        ]),
                        plain: String::new(),
                        image_idx: Some(*image_idx),
                        link_url: Some(img_ref.url.clone()),
                        hits: Vec::new(),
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
                    hits: Vec::new(),
                });
                push_blank(&mut lines);
            }
        }
    }

    if lines.is_empty() {
        lines.push(RenderedLine::blank());
    }

    LayoutResult {
        lines,
        heading_lines,
        image_slots,
        diagram_slots,
        code_block_ranges,
        diagram_ranges,
    }
}

fn render_diagram_block(
    doc: &ParsedMarkdown,
    diagram_idx: usize,
    block_idx: usize,
    content_width: usize,
    left_pad: usize,
    pad_str: &str,
    theme: &Theme,
    images: &ImageManager,
    diagrams: Option<&DiagramCache>,
    rendered_diagrams: Option<&HashSet<usize>>,
    lines: &mut Vec<RenderedLine>,
    diagram_slots: &mut Vec<DiagramSlot>,
    code_block_ranges: &mut Vec<(usize, usize, usize)>,
    diagram_ranges: &mut Vec<(usize, usize, usize)>,
) {
    let Some(diagram) = doc.diagrams.get(diagram_idx) else {
        return;
    };
    let start_line = lines.len();
    let kind_label = match diagram.kind {
        DiagramKind::Mermaid => "mermaid",
        DiagramKind::Latex => "latex",
    };
    let show_render = rendered_diagrams.is_some_and(|set| set.contains(&diagram_idx));
    let max_cols = content_width.min(u16::MAX as usize) as u16;
    let header_hit_start = left_pad;
    if show_render
        && let Some(cache) = diagrams
        && cache.is_ready(diagram_idx)
        && let Some(text) = cache.text_lines(diagram_idx)
    {
        let header = format!("▾ {kind_label}  [d] source");
        push_diagram_header(
            lines,
            pad_str,
            header_hit_start,
            &header,
            diagram_idx,
            block_idx,
            theme,
        );
        for src_line in text {
            let clipped = truncate_display(src_line, content_width);
            lines.push(RenderedLine {
                line: Line::from(vec![
                    Span::raw(pad_str.to_string()),
                    Span::styled(
                        clipped.clone(),
                        Style::default().fg(theme.fg).bg(theme.code_block_bg),
                    ),
                ]),
                plain: clipped,
                image_idx: None,
                link_url: None,
                hits: Vec::new(),
            });
        }
    } else if show_render
        && let Some(cache) = diagrams
        && cache.is_ready(diagram_idx)
        && let Some(size) = cache.estimate_cell_size(
            images.picker(),
            diagram_idx,
            max_cols,
            MAX_INLINE_IMAGE_ROWS,
        )
    {
        let header = format!("▾ {kind_label}  [d] source");
        push_diagram_header(
            lines,
            pad_str,
            header_hit_start,
            &header,
            diagram_idx,
            block_idx,
            theme,
        );
        let slot_start = lines.len();
        diagram_slots.push(DiagramSlot {
            diagram_idx,
            start_line: slot_start,
            target_size: size,
            x_offset: left_pad as u16,
        });
        for _ in 0..size.height {
            lines.push(RenderedLine {
                line: Line::default(),
                plain: String::new(),
                image_idx: None,
                link_url: None,
                hits: Vec::new(),
            });
        }
        let caption = format!("{kind_label}  [{}]", images.protocol_label());
        lines.push(RenderedLine {
            line: Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    caption.clone(),
                    Style::default()
                        .fg(theme.muted)
                        .bg(theme.bg)
                        .add_modifier(Modifier::ITALIC),
                ),
            ]),
            plain: caption,
            image_idx: None,
            link_url: None,
            hits: Vec::new(),
        });
    } else {
        let header = format!("▸ {kind_label}  [d] render");
        push_diagram_header(
            lines,
            pad_str,
            header_hit_start,
            &header,
            diagram_idx,
            block_idx,
            theme,
        );
        if let Some(reason) = diagrams.and_then(|c| c.failure_reason(diagram_idx)) {
            let note = truncate_display(&reason, content_width);
            lines.push(RenderedLine {
                line: Line::from(vec![
                    Span::raw(pad_str.to_string()),
                    Span::styled(
                        note.clone(),
                        Style::default().fg(theme.warning).bg(theme.bg),
                    ),
                ]),
                plain: note,
                image_idx: None,
                link_url: None,
                hits: Vec::new(),
            });
        }
        if diagram.source.is_empty() {
            let empty = "(empty diagram source)".to_string();
            lines.push(RenderedLine {
                line: Line::from(vec![
                    Span::raw(pad_str.to_string()),
                    Span::styled(
                        empty.clone(),
                        Style::default().fg(theme.muted).bg(theme.code_block_bg),
                    ),
                ]),
                plain: empty,
                image_idx: None,
                link_url: None,
                hits: Vec::new(),
            });
        } else {
            for src_line in diagram.source.lines() {
                let clipped = truncate_display(src_line, content_width);
                lines.push(RenderedLine {
                    line: Line::from(vec![
                        Span::raw(pad_str.to_string()),
                        Span::styled(
                            clipped.clone(),
                            Style::default().fg(theme.fg).bg(theme.code_block_bg),
                        ),
                    ]),
                    plain: src_line.to_string(),
                    image_idx: None,
                    link_url: None,
                    hits: Vec::new(),
                });
            }
        }
    }
    let end_line = lines.len().saturating_sub(1);
    diagram_ranges.push((diagram_idx, start_line, end_line));
    if block_idx != usize::MAX {
        code_block_ranges.push((block_idx, start_line, end_line));
    }
}

fn push_diagram_header(
    lines: &mut Vec<RenderedLine>,
    pad_str: &str,
    hit_start: usize,
    header: &str,
    diagram_idx: usize,
    block_idx: usize,
    theme: &Theme,
) {
    let copy_hint = if block_idx == usize::MAX {
        ""
    } else {
        "  [y] copy"
    };
    let full = format!("{header}{copy_hint}");
    let toggle_end = hit_start + header.width();
    let mut hits = vec![HitSpan {
        col_start: hit_start,
        col_end: toggle_end.max(hit_start + 1),
        kind: HitKind::DiagramToggle { diagram_idx },
    }];
    if block_idx != usize::MAX {
        let copy_start = toggle_end;
        hits.push(HitSpan {
            col_start: copy_start,
            col_end: copy_start + copy_hint.width(),
            kind: HitKind::CopyCode { block_idx },
        });
    }
    lines.push(RenderedLine {
        line: Line::from(vec![
            Span::raw(pad_str.to_string()),
            Span::styled(
                full.clone(),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.surface_alt)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        plain: full,
        image_idx: None,
        link_url: None,
        hits,
    });
}

fn span_style(base: Style, inline: &super::parser::InlineStyle, theme: &Theme) -> Style {
    if inline.footnote.is_some() {
        return Style::default()
            .fg(theme.accent_secondary)
            .bg(theme.bg)
            .add_modifier(Modifier::UNDERLINED);
    }
    if inline.code || inline.math {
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

#[derive(Debug, Clone)]
pub struct WrappedLine {
    pub spans: Vec<Span<'static>>,
    pub plain: String,
    pub first_link: Option<String>,
    pub hits: Vec<HitSpan>,
}

fn shift_hits(hits: &[HitSpan], offset: usize) -> Vec<HitSpan> {
    hits.iter()
        .map(|h| HitSpan {
            col_start: h.col_start + offset,
            col_end: h.col_end + offset,
            kind: h.kind.clone(),
        })
        .collect()
}

fn push_hit(hits: &mut Vec<HitSpan>, col_start: usize, col_end: usize, kind: HitKind) {
    if col_end <= col_start {
        return;
    }
    if let Some(last) = hits.last_mut()
        && last.kind == kind
        && last.col_end == col_start
    {
        last.col_end = col_end;
        return;
    }
    hits.push(HitSpan {
        col_start,
        col_end,
        kind,
    });
}

/// Word-wrap inline spans cleanly into visual lines, preserving styles and tracking links.
pub fn wrap_inline_spans(
    spans: &[InlineSpan],
    max_width: usize,
    base_style: Style,
    theme: &Theme,
) -> Vec<(Vec<Span<'static>>, String, Option<String>)> {
    wrap_inline_spans_ex(spans, max_width, base_style, theme)
        .into_iter()
        .map(|w| (w.spans, w.plain, w.first_link))
        .collect()
}

pub fn wrap_inline_spans_ex(
    spans: &[InlineSpan],
    max_width: usize,
    base_style: Style,
    theme: &Theme,
) -> Vec<WrappedLine> {
    let max_w = max_width.max(4);
    let mut out: Vec<WrappedLine> = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = Vec::new();
    let mut cur_plain = String::new();
    let mut cur_link: Option<String> = None;
    let mut cur_hits: Vec<HitSpan> = Vec::new();
    let mut cur_w = 0usize;

    let flush = |out: &mut Vec<WrappedLine>,
                 cur_spans: &mut Vec<Span<'static>>,
                 cur_plain: &mut String,
                 cur_link: &mut Option<String>,
                 cur_hits: &mut Vec<HitSpan>,
                 cur_w: &mut usize| {
        out.push(WrappedLine {
            spans: std::mem::take(cur_spans),
            plain: std::mem::take(cur_plain),
            first_link: cur_link.take(),
            hits: std::mem::take(cur_hits),
        });
        *cur_w = 0;
    };

    for span in spans {
        let st = span_style(base_style, &span.style, theme);
        let text = if span.style.code && !span.style.math {
            format!(" {} ", span.text)
        } else if span.style.math {
            format!("${}$", span.text)
        } else {
            span.text.clone()
        };

        for (seg_idx, seg) in text.split('\n').enumerate() {
            if seg_idx > 0 {
                flush(
                    &mut out,
                    &mut cur_spans,
                    &mut cur_plain,
                    &mut cur_link,
                    &mut cur_hits,
                    &mut cur_w,
                );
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
                    flush(
                        &mut out,
                        &mut cur_spans,
                        &mut cur_plain,
                        &mut cur_link,
                        &mut cur_hits,
                        &mut cur_w,
                    );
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
                            let start = cur_w;
                            cur_plain.push_str(&chunk);
                            cur_spans.push(Span::styled(std::mem::take(&mut chunk), st));
                            record_span_hits(
                                &mut cur_hits,
                                &mut cur_link,
                                start,
                                start + chunk_w,
                                span,
                            );
                            flush(
                                &mut out,
                                &mut cur_spans,
                                &mut cur_plain,
                                &mut cur_link,
                                &mut cur_hits,
                                &mut cur_w,
                            );
                            chunk_w = 0;
                        }
                        chunk.push(ch);
                        chunk_w += cw;
                    }
                    if !chunk.is_empty() {
                        let start = cur_w;
                        cur_plain.push_str(&chunk);
                        cur_spans.push(Span::styled(chunk, st));
                        record_span_hits(
                            &mut cur_hits,
                            &mut cur_link,
                            start,
                            start + chunk_w,
                            span,
                        );
                        cur_w += chunk_w;
                    }
                } else {
                    let start = cur_w;
                    cur_plain.push_str(&tok);
                    cur_spans.push(Span::styled(tok, st));
                    record_span_hits(&mut cur_hits, &mut cur_link, start, start + tok_w, span);
                    cur_w += tok_w;
                }
            }
        }
    }

    if !cur_spans.is_empty() || out.is_empty() {
        out.push(WrappedLine {
            spans: cur_spans,
            plain: cur_plain,
            first_link: cur_link,
            hits: cur_hits,
        });
    }

    out
}

fn record_span_hits(
    hits: &mut Vec<HitSpan>,
    first_link: &mut Option<String>,
    col_start: usize,
    col_end: usize,
    span: &InlineSpan,
) {
    if let Some(url) = &span.style.link_url {
        if first_link.is_none() {
            *first_link = Some(url.clone());
        }
        push_hit(hits, col_start, col_end, HitKind::Link(url.clone()));
    }
    if let Some(label) = &span.style.footnote {
        push_hit(hits, col_start, col_end, HitKind::Footnote(label.clone()));
    }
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
    left_pad: usize,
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
    let table_frame = ncols * 3 + 1;
    let budget = max_width.saturating_sub(table_frame).max(ncols * 3);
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
            hits: Vec::new(),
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

        let wrapped_cols: Vec<Vec<WrappedLine>> = (0..ncols)
            .map(|c| {
                let cell = cells.get(c).map(Vec::as_slice).unwrap_or(&[]);
                wrap_inline_spans_ex(cell, col_widths[c], cell_base, theme)
            })
            .collect();
        let row_height = wrapped_cols.iter().map(Vec::len).max().unwrap_or(1);

        for line_i in 0..row_height {
            let mut spans = vec![
                Span::raw(pad_str.to_string()),
                Span::styled("│", Style::default().fg(theme.border).bg(row_bg)),
            ];
            let mut row_plain_parts = Vec::new();
            let mut hits = Vec::new();
            let mut col_cursor = left_pad + 1; // after left border
            let mut first_link = None;
            for c in 0..ncols {
                let w = col_widths[c];
                let align = alignments.get(c).copied().unwrap_or(TableAlign::Left);
                let wrapped = wrapped_cols[c].get(line_i);
                let (cell_spans, cell_plain, cell_hits, cell_link) = match wrapped {
                    Some(wl) => (
                        wl.spans.clone(),
                        wl.plain.clone(),
                        wl.hits.clone(),
                        wl.first_link.clone(),
                    ),
                    None => (Vec::new(), String::new(), Vec::new(), None),
                };
                if first_link.is_none() {
                    first_link = cell_link;
                }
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
                let content_col = col_cursor + 1 + lpad;
                hits.extend(shift_hits(&cell_hits, content_col));
                spans.extend(cell_spans);
                spans.push(Span::styled(
                    " ".repeat(1 + rpad),
                    Style::default().bg(row_bg),
                ));
                spans.push(Span::styled(
                    "│",
                    Style::default().fg(theme.border).bg(row_bg),
                ));
                col_cursor += 1 + w + 1 + 1; // pad + width + pad + border? wait: "│" + " " + cell + " " + "│"
                // After first border, each cell is: 1 space + content width w + 1 space + border
                // col_cursor started at left_pad+1. After emitting cell: add (1+lpad) + used + (1+rpad) + 1
                // used may be < w, and lpad+used+rpad = w, so cell occupies 1+w+1 + border = w+3
            }
            let _ = col_cursor;
            out.push(RenderedLine {
                line: Line::from(spans),
                plain: row_plain_parts.join(" "),
                image_idx: None,
                link_url: first_link,
                hits,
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

/// Display column of a character index inside `plain`, used by tests and hit helpers.
pub fn display_col_of_byte(plain: &str, byte_idx: usize) -> usize {
    plain
        .get(..byte_idx.min(plain.len()))
        .map(UnicodeWidthStr::width)
        .unwrap_or(0)
}
