use std::ops::Range;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

use super::frontmatter::{Frontmatter, split_frontmatter};
use super::links::slugify_heading;
use super::safety::{MAX_DIAGRAMS, MAX_IMAGES, truncate_markdown};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlign {
    Left,
    Center,
    Right,
}

impl From<Alignment> for TableAlign {
    fn from(a: Alignment) -> Self {
        match a {
            Alignment::None | Alignment::Left => TableAlign::Left,
            Alignment::Center => TableAlign::Center,
            Alignment::Right => TableAlign::Right,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub fn title(self) -> &'static str {
        match self {
            CalloutKind::Note => "NOTE",
            CalloutKind::Tip => "TIP",
            CalloutKind::Important => "IMPORTANT",
            CalloutKind::Warning => "WARNING",
            CalloutKind::Caution => "CAUTION",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            CalloutKind::Note => "ℹ",
            CalloutKind::Tip => "💡",
            CalloutKind::Important => "★",
            CalloutKind::Warning => "▲",
            CalloutKind::Caution => "✖",
        }
    }

    fn parse_marker(s: &str) -> Option<(Self, &str)> {
        let trimmed = s.trim_start();
        let candidates = [
            ("[!NOTE]", CalloutKind::Note),
            ("[!TIP]", CalloutKind::Tip),
            ("[!IMPORTANT]", CalloutKind::Important),
            ("[!WARNING]", CalloutKind::Warning),
            ("[!CAUTION]", CalloutKind::Caution),
        ];
        for (tag, kind) in candidates {
            if let Some(rest) = trimmed.strip_prefix(tag) {
                return Some((kind, rest.trim_start_matches([' ', '\t', '\n'])));
            }
            // Case-insensitive match
            if trimmed.len() >= tag.len()
                && trimmed.is_char_boundary(tag.len())
                && trimmed[..tag.len()].eq_ignore_ascii_case(tag)
            {
                return Some((
                    kind,
                    trimmed[tag.len()..].trim_start_matches([' ', '\t', '\n']),
                ));
            }
        }
        None
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub link_url: Option<String>,
    pub footnote: Option<String>,
    pub math: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub text: String,
    pub style: InlineStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListMarker {
    Bullet,
    Ordered(u64),
    Task(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocItem {
    pub level: u8,
    pub text: String,
    pub slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    pub alt: String,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlockData {
    pub lang: String,
    pub code: String,
    pub diagram_idx: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramKind {
    Mermaid,
    Latex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramRef {
    pub kind: DiagramKind,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FootnoteDef {
    pub label: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskMark {
    pub checked: bool,
    pub range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        spans: Vec<InlineSpan>,
        toc_idx: usize,
    },
    Paragraph {
        spans: Vec<InlineSpan>,
    },
    ListItem {
        depth: usize,
        marker: ListMarker,
        spans: Vec<InlineSpan>,
        task_idx: Option<usize>,
    },
    BlockQuote {
        callout: Option<CalloutKind>,
        paragraphs: Vec<Vec<InlineSpan>>,
    },
    Table {
        alignments: Vec<TableAlign>,
        headers: Vec<Vec<InlineSpan>>,
        rows: Vec<Vec<Vec<InlineSpan>>>,
    },
    CodeBlock {
        block_idx: usize,
    },
    Image {
        image_idx: usize,
    },
    DisplayMath {
        diagram_idx: usize,
    },
    Rule,
}

#[derive(Debug, Clone)]
pub struct ParsedMarkdown {
    pub blocks: Vec<MdBlock>,
    pub toc: Vec<TocItem>,
    pub images: Vec<ImageRef>,
    pub code_blocks: Vec<CodeBlockData>,
    pub diagrams: Vec<DiagramRef>,
    pub footnotes: Vec<FootnoteDef>,
    pub tasks: Vec<TaskMark>,
    pub frontmatter: Option<Frontmatter>,
    pub source: String,
    pub body_offset: usize,
}

#[derive(Debug, Clone)]
enum ListState {
    Unordered,
    Ordered(u64),
}

struct TableBuilder {
    alignments: Vec<TableAlign>,
    headers: Vec<Vec<InlineSpan>>,
    rows: Vec<Vec<Vec<InlineSpan>>>,
    current_row: Vec<Vec<InlineSpan>>,
    current_cell: Vec<InlineSpan>,
    in_cell: bool,
}

fn markdown_options() -> Options {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_GFM);
    opts.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    opts.insert(Options::ENABLE_MATH);
    opts
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn unique_slug(base: &str, used: &mut Vec<String>) -> String {
    let slug = if base.is_empty() {
        "section".to_string()
    } else {
        base.to_string()
    };
    if !used.iter().any(|s| s == &slug) {
        used.push(slug.clone());
        return slug;
    }
    let mut n = 1usize;
    loop {
        let candidate = format!("{base}-{n}");
        if !used.iter().any(|s| s == &candidate) {
            used.push(candidate.clone());
            return candidate;
        }
        n += 1;
    }
}

fn is_mermaid_lang(lang: &str) -> bool {
    let token = lang
        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
        .next()
        .unwrap_or("")
        .trim();
    token.eq_ignore_ascii_case("mermaid")
}

fn is_latex_lang(lang: &str) -> bool {
    let token = lang
        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
        .next()
        .unwrap_or("")
        .trim();
    matches!(
        token.to_ascii_lowercase().as_str(),
        "math" | "latex" | "tex" | "katex"
    )
}

pub fn parse_markdown(input: &str) -> ParsedMarkdown {
    let input = truncate_markdown(input);
    let (frontmatter, body, body_offset) = split_frontmatter(input);
    let opts = markdown_options();
    let parser = Parser::new_ext(body, opts).into_offset_iter();

    let mut blocks: Vec<MdBlock> = Vec::new();
    let mut toc: Vec<TocItem> = Vec::new();
    let mut images: Vec<ImageRef> = Vec::new();
    let mut code_blocks: Vec<CodeBlockData> = Vec::new();
    let mut diagrams: Vec<DiagramRef> = Vec::new();
    let mut footnotes: Vec<FootnoteDef> = Vec::new();
    let mut tasks: Vec<TaskMark> = Vec::new();
    let mut used_slugs: Vec<String> = Vec::new();

    let mut style = InlineStyle::default();
    let mut spans_buf: Vec<InlineSpan> = Vec::new();

    let mut in_heading: Option<u8> = None;
    let mut heading_id: Option<String> = None;
    let mut in_code_block: Option<(String, String)> = None;
    let mut blockquote_depth: usize = 0;
    let mut bq_callout: Option<CalloutKind> = None;
    let mut bq_paragraphs: Vec<Vec<InlineSpan>> = Vec::new();
    let mut list_stack: Vec<ListState> = Vec::new();
    let mut pending_list_item: Option<(usize, ListMarker, Option<usize>)> = None;
    let mut in_image: Option<(String, String, String)> = None; // (url, title, alt_buf)
    let mut table: Option<TableBuilder> = None;
    let mut in_footnote: Option<(String, String)> = None;

    let flush_list_item = |pending: &mut Option<(usize, ListMarker, Option<usize>)>,
                           spans: &mut Vec<InlineSpan>,
                           blocks: &mut Vec<MdBlock>| {
        if let Some((depth, marker, task_idx)) = pending.take()
            && !spans.is_empty()
        {
            blocks.push(MdBlock::ListItem {
                depth,
                marker,
                spans: std::mem::take(spans),
                task_idx,
            });
        }
    };

    for (event, range) in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, id, .. } => {
                    let lvl = heading_level(level);
                    in_heading = Some(lvl);
                    heading_id = id.map(|s| s.to_string());
                    spans_buf.clear();
                }
                Tag::Paragraph => {
                    if pending_list_item.is_none() && table.is_none() && in_footnote.is_none() {
                        spans_buf.clear();
                    }
                }
                Tag::BlockQuote(kind) => {
                    if blockquote_depth == 0 {
                        bq_callout = kind.map(|k| match k {
                            BlockQuoteKind::Note => CalloutKind::Note,
                            BlockQuoteKind::Tip => CalloutKind::Tip,
                            BlockQuoteKind::Important => CalloutKind::Important,
                            BlockQuoteKind::Warning => CalloutKind::Warning,
                            BlockQuoteKind::Caution => CalloutKind::Caution,
                        });
                        bq_paragraphs.clear();
                    }
                    blockquote_depth += 1;
                }
                Tag::CodeBlock(kind) => {
                    flush_list_item(&mut pending_list_item, &mut spans_buf, &mut blocks);
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => info.to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    in_code_block = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    flush_list_item(&mut pending_list_item, &mut spans_buf, &mut blocks);
                    match start {
                        Some(n) => list_stack.push(ListState::Ordered(n)),
                        None => list_stack.push(ListState::Unordered),
                    }
                }
                Tag::Item => {
                    let depth = list_stack.len().saturating_sub(1);
                    let marker = match list_stack.last_mut() {
                        Some(ListState::Ordered(n)) => {
                            let cur = *n;
                            *n += 1;
                            ListMarker::Ordered(cur)
                        }
                        _ => ListMarker::Bullet,
                    };
                    spans_buf.clear();
                    pending_list_item = Some((depth, marker, None));
                }
                Tag::Table(aligns) => {
                    table = Some(TableBuilder {
                        alignments: aligns.into_iter().map(TableAlign::from).collect(),
                        headers: Vec::new(),
                        rows: Vec::new(),
                        current_row: Vec::new(),
                        current_cell: Vec::new(),
                        in_cell: false,
                    });
                }
                Tag::TableHead => {
                    if let Some(t) = table.as_mut() {
                        t.current_row.clear();
                    }
                }
                Tag::TableRow => {
                    if let Some(t) = table.as_mut() {
                        t.current_row.clear();
                    }
                }
                Tag::TableCell => {
                    if let Some(t) = table.as_mut() {
                        t.in_cell = true;
                        t.current_cell.clear();
                    }
                }
                Tag::Emphasis => style.italic = true,
                Tag::Strong => style.bold = true,
                Tag::Strikethrough => style.strikethrough = true,
                Tag::Link { dest_url, .. } => {
                    style.link_url = Some(dest_url.to_string());
                }
                Tag::Image {
                    dest_url, title, ..
                } => {
                    // Flush any text before the image in the same paragraph (outside tables/headings)
                    if !spans_buf.is_empty()
                        && table.is_none()
                        && in_heading.is_none()
                        && in_footnote.is_none()
                    {
                        if blockquote_depth > 0 {
                            bq_paragraphs.push(std::mem::take(&mut spans_buf));
                        } else if pending_list_item.is_some() {
                            flush_list_item(&mut pending_list_item, &mut spans_buf, &mut blocks);
                        } else {
                            blocks.push(MdBlock::Paragraph {
                                spans: std::mem::take(&mut spans_buf),
                            });
                        }
                    }
                    in_image = Some((dest_url.to_string(), title.to_string(), String::new()));
                }
                Tag::FootnoteDefinition(label) => {
                    flush_list_item(&mut pending_list_item, &mut spans_buf, &mut blocks);
                    in_footnote = Some((label.to_string(), String::new()));
                    spans_buf.clear();
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    if let Some(level) = in_heading.take() {
                        let spans = std::mem::take(&mut spans_buf);
                        let plain: String = spans.iter().map(|s| s.text.as_str()).collect();
                        let text = plain.trim().to_string();
                        let base = heading_id
                            .take()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| slugify_heading(&text));
                        let slug = unique_slug(&base, &mut used_slugs);
                        let toc_idx = toc.len();
                        toc.push(TocItem { level, text, slug });
                        blocks.push(MdBlock::Heading {
                            level,
                            spans,
                            toc_idx,
                        });
                    }
                }
                TagEnd::Paragraph => {
                    if in_footnote.is_some() {
                        if !spans_buf.is_empty() {
                            let text: String = spans_buf.iter().map(|s| s.text.as_str()).collect();
                            if let Some((_, buf)) = in_footnote.as_mut() {
                                if !buf.is_empty() {
                                    buf.push('\n');
                                }
                                buf.push_str(text.trim());
                            }
                            spans_buf.clear();
                        }
                    } else if blockquote_depth > 0 {
                        if !spans_buf.is_empty() {
                            bq_paragraphs.push(std::mem::take(&mut spans_buf));
                        }
                    } else if pending_list_item.is_some() {
                        if !spans_buf.is_empty() {
                            spans_buf.push(InlineSpan {
                                text: "\n".to_string(),
                                style: style.clone(),
                            });
                        }
                    } else if table.is_none() && !spans_buf.is_empty() {
                        blocks.push(MdBlock::Paragraph {
                            spans: std::mem::take(&mut spans_buf),
                        });
                    }
                }
                TagEnd::BlockQuote(_) => {
                    blockquote_depth = blockquote_depth.saturating_sub(1);
                    if !spans_buf.is_empty() {
                        bq_paragraphs.push(std::mem::take(&mut spans_buf));
                    }
                    if blockquote_depth == 0 {
                        let mut paras = std::mem::take(&mut bq_paragraphs);
                        let mut callout = bq_callout.take();
                        if callout.is_none()
                            && let Some(first_para) = paras.first_mut()
                            && let Some(first_span) = first_para.first_mut()
                            && let Some((kind, rest)) = CalloutKind::parse_marker(&first_span.text)
                        {
                            callout = Some(kind);
                            if rest.is_empty() {
                                first_para.remove(0);
                                if first_para.is_empty() {
                                    paras.remove(0);
                                }
                            } else {
                                first_span.text = rest.to_string();
                            }
                        }
                        if callout.is_some() || !paras.is_empty() {
                            blocks.push(MdBlock::BlockQuote {
                                callout,
                                paragraphs: paras,
                            });
                        }
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, mut code)) = in_code_block.take() {
                        if code.ends_with('\n') {
                            code.pop();
                        }
                        let diagram_idx = if diagrams.len() >= MAX_DIAGRAMS {
                            None
                        } else if is_mermaid_lang(&lang) {
                            let idx = diagrams.len();
                            diagrams.push(DiagramRef {
                                kind: DiagramKind::Mermaid,
                                source: code.clone(),
                            });
                            Some(idx)
                        } else if is_latex_lang(&lang) {
                            let idx = diagrams.len();
                            diagrams.push(DiagramRef {
                                kind: DiagramKind::Latex,
                                source: code.clone(),
                            });
                            Some(idx)
                        } else {
                            None
                        };
                        let block_idx = code_blocks.len();
                        code_blocks.push(CodeBlockData {
                            lang,
                            code,
                            diagram_idx,
                        });
                        blocks.push(MdBlock::CodeBlock { block_idx });
                    }
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                }
                TagEnd::Item => {
                    flush_list_item(&mut pending_list_item, &mut spans_buf, &mut blocks);
                }
                TagEnd::TableCell => {
                    if let Some(t) = table.as_mut() {
                        t.in_cell = false;
                        let cell = std::mem::take(&mut t.current_cell);
                        t.current_row.push(cell);
                    }
                }
                TagEnd::TableHead => {
                    if let Some(t) = table.as_mut() {
                        t.headers = std::mem::take(&mut t.current_row);
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = table.as_mut() {
                        let row = std::mem::take(&mut t.current_row);
                        if !row.is_empty() {
                            t.rows.push(row);
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(t) = table.take() {
                        blocks.push(MdBlock::Table {
                            alignments: t.alignments,
                            headers: t.headers,
                            rows: t.rows,
                        });
                    }
                }
                TagEnd::Emphasis => style.italic = false,
                TagEnd::Strong => style.bold = false,
                TagEnd::Strikethrough => style.strikethrough = false,
                TagEnd::Link => style.link_url = None,
                TagEnd::Image => {
                    if let Some((url, title, alt)) = in_image.take() {
                        if let Some(t) = table.as_mut()
                            && t.in_cell
                        {
                            let label = if alt.is_empty() { url } else { alt };
                            t.current_cell.push(InlineSpan {
                                text: format!("[{label}]"),
                                style: style.clone(),
                            });
                        } else if in_heading.is_some() {
                            let label = if alt.is_empty() { url } else { alt };
                            spans_buf.push(InlineSpan {
                                text: format!("[{label}]"),
                                style: style.clone(),
                            });
                        } else if in_footnote.is_some() {
                            if let Some((_, buf)) = in_footnote.as_mut() {
                                if !buf.is_empty() {
                                    buf.push(' ');
                                }
                                buf.push_str(&alt);
                            }
                        } else {
                            if images.len() < MAX_IMAGES {
                                let image_idx = images.len();
                                images.push(ImageRef { alt, url, title });
                                blocks.push(MdBlock::Image { image_idx });
                            } else {
                                blocks.push(MdBlock::Paragraph {
                                    spans: vec![InlineSpan {
                                        text: format!(
                                            "[{}]",
                                            if alt.is_empty() { url } else { alt }
                                        ),
                                        style: style.clone(),
                                    }],
                                });
                            }
                        }
                    }
                }
                TagEnd::FootnoteDefinition => {
                    if let Some((label, mut text)) = in_footnote.take() {
                        if !spans_buf.is_empty() {
                            let extra: String = spans_buf.iter().map(|s| s.text.as_str()).collect();
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(extra.trim());
                            spans_buf.clear();
                        }
                        footnotes.push(FootnoteDef { label, text });
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some((_, ref mut code)) = in_code_block {
                    code.push_str(&text);
                } else if let Some((_, _, ref mut alt)) = in_image {
                    alt.push_str(&text);
                } else if let Some((_, ref mut buf)) = in_footnote {
                    buf.push_str(&text);
                } else {
                    let span = InlineSpan {
                        text: text.to_string(),
                        style: style.clone(),
                    };
                    if let Some(t) = table.as_mut()
                        && t.in_cell
                    {
                        t.current_cell.push(span);
                    } else {
                        spans_buf.push(span);
                    }
                }
            }
            Event::Code(code) => {
                if let Some((_, _, ref mut alt)) = in_image {
                    alt.push_str(&code);
                } else if let Some((_, ref mut buf)) = in_footnote {
                    buf.push_str(&code);
                } else {
                    let mut code_style = style.clone();
                    code_style.code = true;
                    let span = InlineSpan {
                        text: code.to_string(),
                        style: code_style,
                    };
                    if let Some(t) = table.as_mut()
                        && t.in_cell
                    {
                        t.current_cell.push(span);
                    } else {
                        spans_buf.push(span);
                    }
                }
            }
            Event::InlineMath(tex) => {
                let mut math_style = style.clone();
                math_style.math = true;
                math_style.code = true;
                let span = InlineSpan {
                    text: tex.to_string(),
                    style: math_style,
                };
                if let Some((_, ref mut buf)) = in_footnote {
                    buf.push_str(&tex);
                } else if let Some(t) = table.as_mut()
                    && t.in_cell
                {
                    t.current_cell.push(span);
                } else {
                    spans_buf.push(span);
                }
            }
            Event::DisplayMath(tex) => {
                flush_list_item(&mut pending_list_item, &mut spans_buf, &mut blocks);
                if diagrams.len() < MAX_DIAGRAMS {
                    let idx = diagrams.len();
                    diagrams.push(DiagramRef {
                        kind: DiagramKind::Latex,
                        source: tex.to_string(),
                    });
                    blocks.push(MdBlock::DisplayMath { diagram_idx: idx });
                } else {
                    blocks.push(MdBlock::Paragraph {
                        spans: vec![InlineSpan {
                            text: tex.to_string(),
                            style: InlineStyle {
                                math: true,
                                code: true,
                                ..InlineStyle::default()
                            },
                        }],
                    });
                }
            }
            Event::SoftBreak => {
                if let Some((_, ref mut buf)) = in_footnote {
                    buf.push(' ');
                } else {
                    let target = if let Some(t) = table.as_mut()
                        && t.in_cell
                    {
                        &mut t.current_cell
                    } else {
                        &mut spans_buf
                    };
                    target.push(InlineSpan {
                        text: " ".to_string(),
                        style: style.clone(),
                    });
                }
            }
            Event::HardBreak => {
                if in_footnote.is_some() {
                    if let Some((_, buf)) = in_footnote.as_mut() {
                        buf.push('\n');
                    }
                } else if blockquote_depth > 0 {
                    if !spans_buf.is_empty() {
                        bq_paragraphs.push(std::mem::take(&mut spans_buf));
                    }
                } else {
                    spans_buf.push(InlineSpan {
                        text: "\n".to_string(),
                        style: style.clone(),
                    });
                }
            }
            Event::Rule => {
                flush_list_item(&mut pending_list_item, &mut spans_buf, &mut blocks);
                blocks.push(MdBlock::Rule);
            }
            Event::TaskListMarker(checked) => {
                let abs = Range {
                    start: range.start + body_offset,
                    end: range.end + body_offset,
                };
                let task_idx = tasks.len();
                tasks.push(TaskMark {
                    checked,
                    range: abs,
                });
                if let Some((_, marker, idx)) = pending_list_item.as_mut() {
                    *marker = ListMarker::Task(checked);
                    *idx = Some(task_idx);
                }
            }
            Event::FootnoteReference(label) => {
                let marker = format!("[^{label}]");
                let mut fn_style = style.clone();
                fn_style.footnote = Some(label.to_string());
                let span = InlineSpan {
                    text: marker,
                    style: fn_style,
                };
                if let Some(t) = table.as_mut()
                    && t.in_cell
                {
                    t.current_cell.push(span);
                } else if in_footnote.is_none() {
                    spans_buf.push(span);
                }
            }
            _ => {}
        }
    }

    flush_list_item(&mut pending_list_item, &mut spans_buf, &mut blocks);

    ParsedMarkdown {
        blocks,
        toc,
        images,
        code_blocks,
        diagrams,
        footnotes,
        tasks,
        frontmatter,
        source: input.to_string(),
        body_offset,
    }
}
