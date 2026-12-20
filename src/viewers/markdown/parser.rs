use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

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
                return Some((kind, trimmed[tag.len()..].trim_start_matches([' ', '\t', '\n'])));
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
    Rule,
}

#[derive(Debug, Clone)]
pub struct ParsedMarkdown {
    pub blocks: Vec<MdBlock>,
    pub toc: Vec<TocItem>,
    pub images: Vec<ImageRef>,
    pub code_blocks: Vec<CodeBlockData>,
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

pub fn parse_markdown(input: &str) -> ParsedMarkdown {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_GFM);

    let parser = Parser::new_ext(input, opts);

    let mut blocks: Vec<MdBlock> = Vec::new();
    let mut toc: Vec<TocItem> = Vec::new();
    let mut images: Vec<ImageRef> = Vec::new();
    let mut code_blocks: Vec<CodeBlockData> = Vec::new();

    let mut style = InlineStyle::default();
    let mut spans_buf: Vec<InlineSpan> = Vec::new();

    let mut in_heading: Option<u8> = None;
    let mut in_code_block: Option<(String, String)> = None;
    let mut blockquote_depth: usize = 0;
    let mut bq_callout: Option<CalloutKind> = None;
    let mut bq_paragraphs: Vec<Vec<InlineSpan>> = Vec::new();
    let mut list_stack: Vec<ListState> = Vec::new();
    let mut pending_list_item: Option<(usize, ListMarker)> = None;
    let mut in_image: Option<(String, String, String)> = None; // (url, title, alt_buf)
    let mut table: Option<TableBuilder> = None;

    let flush_list_item = |pending: &mut Option<(usize, ListMarker)>,
                           spans: &mut Vec<InlineSpan>,
                           blocks: &mut Vec<MdBlock>| {
        if let Some((depth, marker)) = pending.take()
            && !spans.is_empty()
        {
            blocks.push(MdBlock::ListItem {
                depth,
                marker,
                spans: std::mem::take(spans),
            });
        }
    };

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    let lvl = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    in_heading = Some(lvl);
                    spans_buf.clear();
                }
                Tag::Paragraph => {
                    if pending_list_item.is_none() && table.is_none() {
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
                    pending_list_item = Some((depth, marker));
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
                    if !spans_buf.is_empty() && table.is_none() && in_heading.is_none() {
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
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    if let Some(level) = in_heading.take() {
                        let spans = std::mem::take(&mut spans_buf);
                        let plain: String = spans.iter().map(|s| s.text.as_str()).collect();
                        let toc_idx = toc.len();
                        toc.push(TocItem {
                            level,
                            text: plain.trim().to_string(),
                        });
                        blocks.push(MdBlock::Heading {
                            level,
                            spans,
                            toc_idx,
                        });
                    }
                }
                TagEnd::Paragraph => {
                    if blockquote_depth > 0 {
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
                        let block_idx = code_blocks.len();
                        code_blocks.push(CodeBlockData { lang, code });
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
                        } else {
                            let image_idx = images.len();
                            images.push(ImageRef { alt, url, title });
                            blocks.push(MdBlock::Image { image_idx });
                        }
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some((_, ref mut code)) = in_code_block {
                    code.push_str(&text);
                } else if let Some((_, _, ref mut alt)) = in_image {
                    alt.push_str(&text);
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
            Event::SoftBreak => {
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
            Event::HardBreak => {
                if blockquote_depth > 0 {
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
                if let Some((_, ref mut marker)) = pending_list_item {
                    *marker = ListMarker::Task(checked);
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
    }
}
