//! Offline Mermaid renderer: flowchart/graph and sequenceDiagram as Unicode text.
//! No subprocesses, no network, no browser engines.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub const MAX_MERMAID_NODES: usize = 64;
pub const MAX_MERMAID_EDGES: usize = 128;
pub const MAX_MERMAID_PARTICIPANTS: usize = 16;
pub const MAX_MERMAID_MESSAGES: usize = 64;
pub const MAX_MERMAID_LINES: usize = 96;
pub const MAX_MERMAID_COLS: usize = 160;
const MAX_LABEL_CHARS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Td,
    Bt,
    Lr,
    Rl,
}

#[derive(Debug, Clone)]
struct FlowNode {
    id: String,
    label: String,
}

#[derive(Debug, Clone)]
struct FlowEdge {
    from: usize,
    to: usize,
    label: Option<String>,
    dashed: bool,
    thick: bool,
    arrow: bool,
}

#[derive(Debug, Clone)]
struct FlowGraph {
    dir: Direction,
    nodes: Vec<FlowNode>,
    edges: Vec<FlowEdge>,
}

#[derive(Debug, Clone)]
struct SeqParticipant {
    id: String,
    label: String,
}

#[derive(Debug, Clone)]
enum SeqItem {
    Message {
        from: usize,
        to: usize,
        text: String,
        dashed: bool,
    },
    Note {
        left: usize,
        right: usize,
        text: String,
    },
    Group {
        kind: String,
        text: String,
    },
    GroupEnd,
}

#[derive(Debug, Clone)]
struct SeqDiagram {
    participants: Vec<SeqParticipant>,
    items: Vec<SeqItem>,
}

/// Render a sanitized Mermaid source into Unicode terminal lines.
pub fn render_mermaid_unicode(source: &str) -> Result<Vec<String>, String> {
    if source.len() > 64 * 1024 {
        return Err("diagram source exceeds 64 KiB".to_string());
    }
    let cleaned = strip_comments(source);
    let first = first_statement(&cleaned)
        .ok_or_else(|| "Mermaid: empty diagram".to_string())?
        .to_ascii_lowercase();
    let lines = if first.starts_with("graph") || first.starts_with("flowchart") {
        render_flow(&parse_flow(&cleaned)?)?
    } else if first.starts_with("sequencediagram") {
        render_sequence(&parse_sequence(&cleaned)?)?
    } else {
        return Err("Mermaid: unsupported diagram type; showing source".to_string());
    };
    if lines.is_empty() {
        return Err("Mermaid: empty render; showing source".to_string());
    }
    if lines.len() > MAX_MERMAID_LINES {
        return Err("Mermaid: diagram exceeds line limit; showing source".to_string());
    }
    if lines.iter().any(|l| l.width() > MAX_MERMAID_COLS) {
        return Err("Mermaid: diagram exceeds width limit; showing source".to_string());
    }
    Ok(lines)
}

fn strip_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("%%") {
            continue;
        }
        if let Some(idx) = line.find("%%") {
            out.push_str(&line[..idx]);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

fn first_statement(source: &str) -> Option<&str> {
    source
        .lines()
        .flat_map(|line| line.split(';'))
        .map(str::trim)
        .find(|s| !s.is_empty())
}

fn statements(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in source.lines() {
        for part in split_statements(line) {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

fn split_statements(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut quote: Option<char> = None;
    for (i, ch) in line.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == ';' => {
                parts.push(&line[start..i]);
                start = i + 1;
            }
            None => {}
        }
    }
    parts.push(&line[start..]);
    parts
}

fn parse_flow(source: &str) -> Result<FlowGraph, String> {
    let stmts = statements(source);
    let header = stmts
        .first()
        .ok_or_else(|| "Mermaid: empty flowchart".to_string())?;
    let (dir, rest) = parse_flow_header(header)?;
    let mut graph = FlowGraph {
        dir,
        nodes: Vec::new(),
        edges: Vec::new(),
    };
    if !rest.is_empty() {
        parse_flow_statement(&mut graph, rest)?;
    }
    for stmt in stmts.iter().skip(1) {
        parse_flow_statement(&mut graph, stmt)?;
    }
    if graph.nodes.is_empty() {
        return Err("Mermaid: flowchart has no nodes".to_string());
    }
    if graph.nodes.len() > MAX_MERMAID_NODES {
        return Err("Mermaid: too many nodes".to_string());
    }
    if graph.edges.len() > MAX_MERMAID_EDGES {
        return Err("Mermaid: too many edges".to_string());
    }
    Ok(graph)
}

fn parse_flow_header(header: &str) -> Result<(Direction, &str), String> {
    let lower = header.to_ascii_lowercase();
    let rest = if lower.starts_with("flowchart") {
        header[9..].trim_start()
    } else if lower.starts_with("graph") {
        header[5..].trim_start()
    } else {
        return Err("Mermaid: expected graph or flowchart".to_string());
    };
    if rest.is_empty() {
        return Ok((Direction::Td, ""));
    }
    let token = rest
        .split(|c: char| c.is_whitespace() || c == ';')
        .next()
        .unwrap_or("");
    let dir = match token.to_ascii_uppercase().as_str() {
        "TD" | "TB" => Direction::Td,
        "BT" => Direction::Bt,
        "LR" => Direction::Lr,
        "RL" => Direction::Rl,
        _ => {
            return Ok((Direction::Td, rest));
        }
    };
    Ok((dir, rest[token.len()..].trim_start()))
}

fn parse_flow_statement(graph: &mut FlowGraph, stmt: &str) -> Result<(), String> {
    let lower = stmt.to_ascii_lowercase();
    if lower.starts_with("subgraph")
        || lower == "end"
        || lower.starts_with("classdef")
        || lower.starts_with("class ")
        || lower.starts_with("style ")
        || lower.starts_with("linkstyle")
        || lower.starts_with("click ")
        || lower.starts_with("direction ")
        || lower.starts_with("acctitle")
        || lower.starts_with("accdescr")
        || lower.starts_with("title ")
    {
        return Ok(());
    }
    parse_flow_chain(graph, stmt)
}

fn parse_flow_chain(graph: &mut FlowGraph, stmt: &str) -> Result<(), String> {
    let chars: Vec<char> = stmt.chars().collect();
    let mut i = 0usize;
    skip_ws(&chars, &mut i);
    let first = parse_node_token(&chars, &mut i)?;
    let mut prev = intern_node(graph, first)?;
    loop {
        skip_ws(&chars, &mut i);
        if i >= chars.len() {
            return Ok(());
        }
        let edge = parse_edge_token(&chars, &mut i)?;
        skip_ws(&chars, &mut i);
        let next = parse_node_token(&chars, &mut i)?;
        let to = intern_node(graph, next)?;
        if graph.edges.len() >= MAX_MERMAID_EDGES {
            return Err("Mermaid: too many edges".to_string());
        }
        graph.edges.push(FlowEdge {
            from: prev,
            to,
            label: edge.label,
            dashed: edge.dashed,
            thick: edge.thick,
            arrow: edge.arrow,
        });
        prev = to;
    }
}

struct ParsedNode {
    id: String,
    label: String,
}

struct ParsedEdge {
    label: Option<String>,
    dashed: bool,
    thick: bool,
    arrow: bool,
}

fn intern_node(graph: &mut FlowGraph, node: ParsedNode) -> Result<usize, String> {
    if let Some(idx) = graph.nodes.iter().position(|n| n.id == node.id) {
        if node.label != node.id {
            graph.nodes[idx].label = clip_label(&node.label);
        }
        return Ok(idx);
    }
    if graph.nodes.len() >= MAX_MERMAID_NODES {
        return Err("Mermaid: too many nodes".to_string());
    }
    graph.nodes.push(FlowNode {
        id: node.id,
        label: clip_label(&node.label),
    });
    Ok(graph.nodes.len() - 1)
}

fn parse_node_token(chars: &[char], i: &mut usize) -> Result<ParsedNode, String> {
    skip_ws(chars, i);
    if *i >= chars.len() {
        return Err("Mermaid: expected node".to_string());
    }
    let start = *i;
    if chars[*i] == '"' || chars[*i] == '\'' {
        return Err("Mermaid: quoted node id is unsupported".to_string());
    }
    while *i < chars.len() && is_id_char(chars[*i]) {
        *i += 1;
    }
    if *i == start {
        return Err("Mermaid: expected node id".to_string());
    }
    let id: String = chars[start..*i].iter().collect();
    let mut label = id.clone();
    if *i < chars.len()
        && let Some((open, close)) = node_shape(chars, *i)
    {
        *i += open.len();
        let text = parse_bracket_label(chars, i, close)?;
        if !text.is_empty() {
            label = text;
        }
    }
    Ok(ParsedNode { id, label })
}

fn node_shape(chars: &[char], i: usize) -> Option<(&'static [char], &'static [char])> {
    let rest = &chars[i..];
    if rest.starts_with(&['(', '(']) {
        Some((&['(', '('], &[')', ')']))
    } else if rest.starts_with(&['[', '[']) {
        Some((&['[', '['], &[']', ']']))
    } else if rest.starts_with(&['[', '(']) {
        Some((&['[', '('], &[')', ']']))
    } else if rest.first() == Some(&'[') {
        Some((&['['], &[']']))
    } else if rest.first() == Some(&'(') {
        Some((&['('], &[')']))
    } else if rest.first() == Some(&'{') {
        Some((&['{'], &['}']))
    } else if rest.first() == Some(&'>') {
        Some((&['>'], &[']']))
    } else {
        None
    }
}

fn parse_bracket_label(chars: &[char], i: &mut usize, close: &[char]) -> Result<String, String> {
    let mut quote: Option<char> = None;
    let start = *i;
    while *i < chars.len() {
        let ch = chars[*i];
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if chars[*i..].starts_with(close) => {
                let raw: String = chars[start..*i].iter().collect();
                *i += close.len();
                return Ok(unquote_label(raw.trim()));
            }
            None => {}
        }
        *i += 1;
    }
    Err("Mermaid: unclosed node label".to_string())
}

fn parse_edge_token(chars: &[char], i: &mut usize) -> Result<ParsedEdge, String> {
    skip_ws(chars, i);
    if *i >= chars.len() {
        return Err("Mermaid: expected edge".to_string());
    }
    let rest: String = chars[*i..].iter().collect();
    let (kind, consumed, dashed, thick, arrow) = match_edge_op(&rest)
        .ok_or_else(|| format!("Mermaid: unsupported flowchart syntax near {}", rest.trim()))?;
    *i += consumed;
    let mut label = None;
    skip_ws(chars, i);
    if *i < chars.len() && chars[*i] == '|' {
        *i += 1;
        let start = *i;
        while *i < chars.len() && chars[*i] != '|' {
            *i += 1;
        }
        if *i >= chars.len() {
            return Err("Mermaid: unclosed edge label".to_string());
        }
        let text: String = chars[start..*i].iter().collect();
        *i += 1;
        let clipped = clip_label(text.trim());
        if !clipped.is_empty() {
            label = Some(clipped);
        }
    } else if kind == EdgeKind::Text {
        skip_ws(chars, i);
        let start = *i;
        while *i < chars.len() && !starts_edge(&chars[*i..]) && !is_node_start(chars, *i) {
            *i += 1;
        }
        let text: String = chars[start..*i].iter().collect();
        skip_ws(chars, i);
        let rest_after: String = chars[*i..].iter().collect();
        let Some((_, consumed2, dashed2, thick2, arrow2)) = match_edge_op(&rest_after) else {
            return Err("Mermaid: expected edge after label".to_string());
        };
        *i += consumed2;
        let clipped = clip_label(text.trim());
        if !clipped.is_empty() {
            label = Some(clipped);
        }
        return Ok(ParsedEdge {
            label,
            dashed: dashed2,
            thick: thick2,
            arrow: arrow2,
        });
    }
    Ok(ParsedEdge {
        label,
        dashed,
        thick,
        arrow,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeKind {
    Plain,
    Text,
}

fn match_edge_op(rest: &str) -> Option<(EdgeKind, usize, bool, bool, bool)> {
    const OPS: &[(&str, bool, bool, bool, EdgeKind)] = &[
        ("-.->", true, false, true, EdgeKind::Plain),
        ("-.-", true, false, false, EdgeKind::Plain),
        ("==>", false, true, true, EdgeKind::Plain),
        ("===", false, true, false, EdgeKind::Plain),
        ("-->", false, false, true, EdgeKind::Plain),
        ("---", false, false, false, EdgeKind::Plain),
        ("--", false, false, false, EdgeKind::Text),
        ("->", false, false, true, EdgeKind::Plain),
    ];
    for (op, dashed, thick, arrow, kind) in OPS {
        if rest.starts_with(op) {
            return Some((*kind, op.chars().count(), *dashed, *thick, *arrow));
        }
    }
    None
}

fn starts_edge(chars: &[char]) -> bool {
    let rest: String = chars.iter().collect();
    match_edge_op(rest.trim_start()).is_some()
}

fn is_node_start(chars: &[char], i: usize) -> bool {
    chars.get(i).is_some_and(|c| is_id_char(*c))
}

fn is_id_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn skip_ws(chars: &[char], i: &mut usize) {
    while *i < chars.len() && chars[*i].is_whitespace() {
        *i += 1;
    }
}

fn unquote_label(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 {
        let bytes = t.as_bytes();
        if (bytes[0] == b'"' && bytes[t.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[t.len() - 1] == b'\'')
        {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

fn clip_label(s: &str) -> String {
    let mut out = String::new();
    for (n, ch) in s.chars().enumerate() {
        if n >= MAX_LABEL_CHARS {
            out.push('…');
            break;
        }
        if ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_sequence(source: &str) -> Result<SeqDiagram, String> {
    let stmts = statements(source);
    if stmts.is_empty() {
        return Err("Mermaid: empty sequence diagram".to_string());
    }
    let mut diag = SeqDiagram {
        participants: Vec::new(),
        items: Vec::new(),
    };
    for (idx, stmt) in stmts.iter().enumerate() {
        if idx == 0 && stmt.to_ascii_lowercase().starts_with("sequencediagram") {
            continue;
        }
        parse_sequence_statement(&mut diag, stmt)?;
    }
    if diag.participants.is_empty() {
        return Err("Mermaid: sequence diagram has no participants".to_string());
    }
    if diag.participants.len() > MAX_MERMAID_PARTICIPANTS {
        return Err("Mermaid: too many participants".to_string());
    }
    if diag.items.len() > MAX_MERMAID_MESSAGES {
        return Err("Mermaid: too many sequence items".to_string());
    }
    Ok(diag)
}

fn parse_sequence_statement(diag: &mut SeqDiagram, stmt: &str) -> Result<(), String> {
    let lower = stmt.to_ascii_lowercase();
    if lower.starts_with("participant ") || lower.starts_with("actor ") {
        let rest = if lower.starts_with("actor ") {
            stmt[6..].trim()
        } else {
            stmt[12..].trim()
        };
        let (id, label) = split_as(rest);
        intern_participant(diag, &id, &label)?;
        return Ok(());
    }
    if lower.starts_with("note ") {
        let item = parse_note(diag, stmt)?;
        diag.items.push(item);
        return Ok(());
    }
    if lower == "end" {
        diag.items.push(SeqItem::GroupEnd);
        return Ok(());
    }
    for kind in [
        "loop", "alt", "else", "opt", "par", "and", "critical", "break", "rect",
    ] {
        if lower == kind || lower.starts_with(&format!("{kind} ")) {
            let text = stmt[kind.len()..].trim();
            diag.items.push(SeqItem::Group {
                kind: kind.to_string(),
                text: clip_label(text),
            });
            return Ok(());
        }
    }
    if lower.starts_with("activate ")
        || lower.starts_with("deactivate ")
        || lower.starts_with("autonumber")
        || lower.starts_with("title ")
        || lower.starts_with("acctitle")
        || lower.starts_with("accdescr")
    {
        return Ok(());
    }
    parse_sequence_message(diag, stmt)
}

fn split_as(rest: &str) -> (String, String) {
    if let Some(idx) = rest.to_ascii_lowercase().find(" as ") {
        let id = rest[..idx].trim().to_string();
        let label = unquote_label(rest[idx + 4..].trim());
        (id, label)
    } else {
        let id = rest.trim().to_string();
        (id.clone(), id)
    }
}

fn intern_participant(diag: &mut SeqDiagram, id: &str, label: &str) -> Result<usize, String> {
    let id = id.trim();
    if id.is_empty() || id.chars().any(|c| c.is_control()) {
        return Err("Mermaid: invalid participant".to_string());
    }
    if let Some(idx) = diag.participants.iter().position(|p| p.id == id) {
        if label != id {
            diag.participants[idx].label = clip_label(label);
        }
        return Ok(idx);
    }
    if diag.participants.len() >= MAX_MERMAID_PARTICIPANTS {
        return Err("Mermaid: too many participants".to_string());
    }
    diag.participants.push(SeqParticipant {
        id: id.to_string(),
        label: clip_label(label),
    });
    Ok(diag.participants.len() - 1)
}

fn parse_note(diag: &mut SeqDiagram, stmt: &str) -> Result<SeqItem, String> {
    let rest = stmt[4..].trim();
    let lower = rest.to_ascii_lowercase();
    let (left, right, text) = if let Some(after) = lower.strip_prefix("left of ") {
        let orig = &rest[rest.len() - after.len()..];
        let (who, text) = split_colon(orig)?;
        let idx = intern_participant(diag, who.trim(), who.trim())?;
        (idx, idx, text)
    } else if let Some(after) = lower.strip_prefix("right of ") {
        let orig = &rest[rest.len() - after.len()..];
        let (who, text) = split_colon(orig)?;
        let idx = intern_participant(diag, who.trim(), who.trim())?;
        (idx, idx, text)
    } else if let Some(after) = lower.strip_prefix("over ") {
        let orig = &rest[rest.len() - after.len()..];
        let (who, text) = split_colon(orig)?;
        let mut parts = who.split(',');
        let a = parts.next().unwrap_or("").trim();
        let b = parts.next().unwrap_or(a).trim();
        let left = intern_participant(diag, a, a)?;
        let right = intern_participant(diag, b, b)?;
        (left.min(right), left.max(right), text)
    } else {
        return Err("Mermaid: unsupported note".to_string());
    };
    Ok(SeqItem::Note {
        left,
        right,
        text: clip_label(&text),
    })
}

fn split_colon(s: &str) -> Result<(&str, String), String> {
    let Some(idx) = s.find(':') else {
        return Err("Mermaid: expected ':' in sequence statement".to_string());
    };
    Ok((s[..idx].trim(), s[idx + 1..].trim().to_string()))
}

fn parse_sequence_message(diag: &mut SeqDiagram, stmt: &str) -> Result<(), String> {
    const ARROWS: &[(&str, bool)] = &[
        ("-->>", true),
        ("-->", true),
        ("--x", true),
        ("--)", true),
        ("->>", false),
        ("->", false),
        ("-x", false),
        ("-)", false),
    ];
    let mut found: Option<(usize, &str, bool)> = None;
    for (arrow, dashed) in ARROWS {
        if let Some(idx) = stmt.find(arrow) {
            found = Some((idx, arrow, *dashed));
            break;
        }
    }
    let Some((idx, arrow, dashed)) = found else {
        return Err(format!("Mermaid: unsupported sequence syntax: {stmt}"));
    };
    let from_id = stmt[..idx].trim();
    let after = stmt[idx + arrow.len()..].trim();
    let (to_id, text) = if let Some(colon) = after.find(':') {
        (after[..colon].trim(), after[colon + 1..].trim())
    } else {
        (after, "")
    };
    let from = intern_participant(diag, from_id, from_id)?;
    let to = intern_participant(diag, to_id, to_id)?;
    diag.items.push(SeqItem::Message {
        from,
        to,
        text: clip_label(text),
        dashed,
    });
    Ok(())
}

fn render_flow(graph: &FlowGraph) -> Result<Vec<String>, String> {
    match graph.dir {
        Direction::Td => render_flow_td(graph),
        Direction::Bt => {
            let mut lines = render_flow_td(graph)?;
            lines.reverse();
            for line in &mut lines {
                *line = mirror_vertical_glyphs(line);
            }
            Ok(lines)
        }
        Direction::Lr => render_flow_lr(graph),
        Direction::Rl => {
            let lines = render_flow_lr(graph)?;
            Ok(lines
                .into_iter()
                .map(|l| mirror_horizontal_line(&l))
                .collect())
        }
    }
}

fn ranks_of(graph: &FlowGraph) -> Vec<Vec<usize>> {
    let n = graph.nodes.len();
    let mut rank = vec![0usize; n];
    for _ in 0..n {
        let mut changed = false;
        for edge in &graph.edges {
            if edge.from < n && edge.to < n {
                let next = rank[edge.from].saturating_add(1);
                if next > rank[edge.to] && next < n {
                    rank[edge.to] = next;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut ranks = vec![Vec::new(); max_rank + 1];
    for (idx, r) in rank.into_iter().enumerate() {
        ranks[r].push(idx);
    }
    ranks.retain(|r| !r.is_empty());
    ranks
}

fn node_box(label: &str) -> [String; 3] {
    let shown = if label.is_empty() { " " } else { label };
    let body = format!(" {shown} ");
    let bar = "─".repeat(body.width());
    [format!("┌{bar}┐"), format!("│{body}│"), format!("└{bar}┘")]
}

fn render_flow_td(graph: &FlowGraph) -> Result<Vec<String>, String> {
    let ranks = ranks_of(graph);
    let boxes: Vec<[String; 3]> = graph.nodes.iter().map(|n| node_box(&n.label)).collect();
    let mut rank_widths = Vec::new();
    for rank in &ranks {
        let mut w = 0usize;
        for (i, idx) in rank.iter().enumerate() {
            if i > 0 {
                w += 3;
            }
            w += boxes[*idx][0].width();
        }
        rank_widths.push(w.max(1));
    }
    let canvas_w = rank_widths.iter().copied().max().unwrap_or(1).max(1);
    if canvas_w > MAX_MERMAID_COLS {
        return Err("Mermaid: diagram exceeds width limit; showing source".to_string());
    }
    let mut lines = Vec::new();
    for (ri, rank) in ranks.iter().enumerate() {
        let pad = (canvas_w.saturating_sub(rank_widths[ri])) / 2;
        let mut rows = [String::new(), String::new(), String::new()];
        for row in &mut rows {
            row.push_str(&" ".repeat(pad));
        }
        let mut centers = Vec::new();
        for (i, idx) in rank.iter().enumerate() {
            if i > 0 {
                for row in &mut rows {
                    row.push_str("   ");
                }
            }
            let start = rows[0].width();
            for (r, row) in rows.iter_mut().enumerate() {
                row.push_str(&boxes[*idx][r]);
            }
            centers.push(start + boxes[*idx][0].width() / 2);
        }
        for row in rows {
            lines.push(pad_to(&row, canvas_w));
        }
        if ri + 1 < ranks.len() {
            let next = &ranks[ri + 1];
            let mut down = vec![' '; canvas_w];
            let mut across = vec![' '; canvas_w];
            let mut arrows = vec![' '; canvas_w];
            for edge in &graph.edges {
                let Some(from_pos) = rank.iter().position(|n| *n == edge.from) else {
                    continue;
                };
                let Some(to_pos) = next.iter().position(|n| *n == edge.to) else {
                    continue;
                };
                let x1 = centers[from_pos].min(canvas_w.saturating_sub(1));
                let next_pad = (canvas_w.saturating_sub(rank_widths[ri + 1])) / 2;
                let mut x2 = next_pad;
                for (i, idx) in next.iter().enumerate() {
                    if i == to_pos {
                        x2 += boxes[*idx][0].width() / 2;
                        break;
                    }
                    x2 += boxes[*idx][0].width() + 3;
                }
                x2 = x2.min(canvas_w.saturating_sub(1));
                down[x1] = if edge.thick { '┃' } else { '│' };
                let (a, b) = if x1 <= x2 { (x1, x2) } else { (x2, x1) };
                let fill = if edge.dashed {
                    '┄'
                } else if edge.thick {
                    '━'
                } else {
                    '─'
                };
                for cell in across.iter_mut().take(b + 1).skip(a) {
                    *cell = fill;
                }
                across[x1] = if x1 == x2 {
                    '│'
                } else if x1 < x2 {
                    '└'
                } else {
                    '┘'
                };
                across[x2] = if x1 == x2 {
                    '│'
                } else if x1 < x2 {
                    '┐'
                } else {
                    '┌'
                };
                if x1 == x2 {
                    across[x1] = '│';
                }
                arrows[x2] = if edge.arrow { '▼' } else { '│' };
                if let Some(label) = &edge.label {
                    place_label(&mut across, ((a + b) / 2).saturating_add(1), label);
                }
            }
            lines.push(chars_to_string(&down));
            lines.push(chars_to_string(&across));
            lines.push(chars_to_string(&arrows));
        }
    }
    Ok(trim_diagram_lines(lines))
}

fn render_flow_lr(graph: &FlowGraph) -> Result<Vec<String>, String> {
    let ranks = ranks_of(graph);
    let boxes: Vec<[String; 3]> = graph.nodes.iter().map(|n| node_box(&n.label)).collect();
    let col_widths: Vec<usize> = ranks
        .iter()
        .map(|rank| {
            rank.iter()
                .map(|idx| boxes[*idx][0].width())
                .max()
                .unwrap_or(1)
        })
        .collect();
    let col_heights: Vec<usize> = ranks.iter().map(|rank| rank.len() * 4 - 1).collect();
    let canvas_h = col_heights.iter().copied().max().unwrap_or(3).max(3);
    let gap = 5usize;
    let canvas_w = col_widths.iter().sum::<usize>() + gap * ranks.len().saturating_sub(1);
    if canvas_w > MAX_MERMAID_COLS || canvas_h > MAX_MERMAID_LINES {
        return Err("Mermaid: diagram exceeds size limit; showing source".to_string());
    }
    let mut grid = vec![vec![' '; canvas_w]; canvas_h];
    let mut centers: Vec<Vec<(usize, usize)>> = vec![Vec::new(); ranks.len()];
    let mut x = 0usize;
    for (ri, rank) in ranks.iter().enumerate() {
        let col_h = col_heights[ri];
        let y0 = (canvas_h.saturating_sub(col_h)) / 2;
        for (ni, idx) in rank.iter().enumerate() {
            let y = y0 + ni * 4;
            let box_w = boxes[*idx][0].width();
            let x_off = x + (col_widths[ri].saturating_sub(box_w)) / 2;
            for (r, row) in boxes[*idx].iter().enumerate() {
                put_str(&mut grid, x_off, y + r, row);
            }
            centers[ri].push((x_off + box_w, y + 1));
        }
        if ri + 1 < ranks.len() {
            let arrow_x = x + col_widths[ri] + 1;
            for edge in &graph.edges {
                let Some(from_i) = rank.iter().position(|n| *n == edge.from) else {
                    continue;
                };
                let Some(to_i) = ranks[ri + 1].iter().position(|n| *n == edge.to) else {
                    continue;
                };
                let (_, y1) = centers[ri][from_i];
                let y2 = {
                    let col_h = col_heights[ri + 1];
                    let y0 = (canvas_h.saturating_sub(col_h)) / 2;
                    y0 + to_i * 4 + 1
                };
                let ch = if edge.dashed {
                    '┄'
                } else if edge.thick {
                    '━'
                } else {
                    '─'
                };
                for dx in 0..3 {
                    put_char(&mut grid, arrow_x + dx, y1, ch);
                }
                if y1 != y2 {
                    let (a, b) = if y1 < y2 { (y1, y2) } else { (y2, y1) };
                    for y in a..=b {
                        put_char(&mut grid, arrow_x + 2, y, '│');
                    }
                    put_char(&mut grid, arrow_x + 2, y1, if y1 < y2 { '┐' } else { '┘' });
                    put_char(&mut grid, arrow_x + 3, y2, '─');
                    put_char(
                        &mut grid,
                        arrow_x + 4,
                        y2,
                        if edge.arrow { '►' } else { '─' },
                    );
                } else {
                    put_char(
                        &mut grid,
                        arrow_x + 3,
                        y1,
                        if edge.arrow { '►' } else { '─' },
                    );
                }
                if let Some(label) = &edge.label {
                    put_str(&mut grid, arrow_x, y1.saturating_sub(1), label);
                }
            }
        }
        x += col_widths[ri] + gap;
    }
    Ok(trim_diagram_lines(
        grid.into_iter().map(|row| chars_to_string(&row)).collect(),
    ))
}

fn render_sequence(diag: &SeqDiagram) -> Result<Vec<String>, String> {
    let cols: Vec<usize> = diag
        .participants
        .iter()
        .map(|p| p.label.width().max(6) + 4)
        .collect();
    let canvas_w = cols.iter().sum::<usize>().max(8);
    if canvas_w > MAX_MERMAID_COLS {
        return Err("Mermaid: diagram exceeds width limit; showing source".to_string());
    }
    let centers: Vec<usize> = {
        let mut x = 0usize;
        let mut out = Vec::new();
        for w in &cols {
            out.push(x + w / 2);
            x += w;
        }
        out
    };
    let mut lines = Vec::new();
    let mut header = vec![' '; canvas_w];
    for (i, p) in diag.participants.iter().enumerate() {
        let start = centers[i].saturating_sub(p.label.width() / 2);
        put_label_chars(&mut header, start, &p.label);
    }
    lines.push(chars_to_string(&header));
    lines.push(lifeline_row(&centers, canvas_w));
    for item in &diag.items {
        match item {
            SeqItem::Message {
                from,
                to,
                text,
                dashed,
            } => {
                if !text.is_empty() {
                    let mut label = vec![' '; canvas_w];
                    let mid = (centers[*from] + centers[*to]) / 2;
                    let start = mid.saturating_sub(text.width() / 2);
                    put_label_chars(&mut label, start, text);
                    lines.push(chars_to_string(&label));
                }
                lines.push(sequence_arrow_row(&centers, canvas_w, *from, *to, *dashed));
                lines.push(lifeline_row(&centers, canvas_w));
            }
            SeqItem::Note { left, right, text } => {
                let mut row = lifeline_row(&centers, canvas_w).chars().collect::<Vec<_>>();
                let x1 = centers[*left].min(centers[*right]);
                let x2 = centers[*left].max(centers[*right]);
                let note = format!("[{text}]");
                let start = x1.min(canvas_w.saturating_sub(note.width()));
                put_label_chars(&mut row, start.max(x1.saturating_sub(1)), &note);
                let _ = x2;
                lines.push(chars_to_string(&row));
                lines.push(lifeline_row(&centers, canvas_w));
            }
            SeqItem::Group { kind, text } => {
                let label = if text.is_empty() {
                    format!("┌ {kind}")
                } else {
                    format!("┌ {kind} {text}")
                };
                lines.push(label);
                lines.push(lifeline_row(&centers, canvas_w));
            }
            SeqItem::GroupEnd => {
                lines.push("└".to_string());
                lines.push(lifeline_row(&centers, canvas_w));
            }
        }
        if lines.len() > MAX_MERMAID_LINES {
            return Err("Mermaid: diagram exceeds line limit; showing source".to_string());
        }
    }
    Ok(trim_diagram_lines(lines))
}

fn sequence_arrow_row(
    centers: &[usize],
    canvas_w: usize,
    from: usize,
    to: usize,
    dashed: bool,
) -> String {
    let mut row: Vec<char> = lifeline_row(centers, canvas_w).chars().collect();
    let x1 = centers[from];
    let x2 = centers[to];
    let fill = if dashed { '┄' } else { '─' };
    if x1 == x2 {
        put_char_row(&mut row, x1, '┐');
        return chars_to_string(&row);
    }
    let (a, b) = if x1 < x2 { (x1, x2) } else { (x2, x1) };
    for x in a..=b {
        if row.get(x) == Some(&'│') && x != x1 && x != x2 {
            row[x] = '┼';
        } else {
            row[x] = fill;
        }
    }
    if x1 < x2 {
        row[x2] = '►';
        row[x1] = '├';
    } else {
        row[x2] = '◄';
        row[x1] = '┤';
    }
    chars_to_string(&row)
}

fn lifeline_row(centers: &[usize], canvas_w: usize) -> String {
    let mut row = vec![' '; canvas_w];
    for c in centers {
        if *c < canvas_w {
            row[*c] = '│';
        }
    }
    chars_to_string(&row)
}

fn place_label(row: &mut [char], start: usize, label: &str) {
    put_label_chars(row, start, label);
}

fn put_label_chars(row: &mut [char], start: usize, label: &str) {
    let mut x = start;
    for ch in label.chars() {
        if x >= row.len() {
            break;
        }
        row[x] = ch;
        x += ch.width().unwrap_or(1).max(1);
        if ch.width().unwrap_or(1) > 1 && x - 1 < row.len() {
            // Keep a spacer cell after a wide character so later ASCII stays aligned.
            if x < row.len() {
                row[x] = ' ';
            }
        }
    }
}

fn put_str(grid: &mut [Vec<char>], x: usize, y: usize, s: &str) {
    if y >= grid.len() {
        return;
    }
    for (col, ch) in (x..).zip(s.chars()) {
        if col >= grid[y].len() {
            break;
        }
        grid[y][col] = ch;
    }
}

fn put_char(grid: &mut [Vec<char>], x: usize, y: usize, ch: char) {
    if y < grid.len() && x < grid[y].len() {
        grid[y][x] = ch;
    }
}

fn put_char_row(row: &mut [char], x: usize, ch: char) {
    if x < row.len() {
        row[x] = ch;
    }
}

fn chars_to_string(chars: &[char]) -> String {
    chars.iter().collect::<String>().trim_end().to_string()
}

fn pad_to(s: &str, width: usize) -> String {
    let w = s.width();
    if w >= width {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(width - w))
    }
}

fn trim_diagram_lines(lines: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = lines
        .into_iter()
        .map(|l| l.trim_end().to_string())
        .collect();
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

fn is_diagram_glyph(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '┌'
            | '┐'
            | '└'
            | '┘'
            | '─'
            | '│'
            | '├'
            | '┤'
            | '┬'
            | '┴'
            | '┼'
            | '►'
            | '◄'
            | '▶'
            | '◀'
            | '▼'
            | '▲'
            | '━'
            | '┃'
            | '┄'
            | '┅'
            | '┆'
            | '┇'
    )
}

fn mirror_horizontal_line(line: &str) -> String {
    let mut chars: Vec<char> = line
        .chars()
        .rev()
        .map(|ch| match ch {
            '┌' => '┐',
            '┐' => '┌',
            '└' => '┘',
            '┘' => '└',
            '├' => '┤',
            '┤' => '├',
            '►' => '◄',
            '◄' => '►',
            '▶' => '◀',
            '◀' => '▶',
            other => other,
        })
        .collect();
    let mut i = 0usize;
    while i < chars.len() {
        if is_diagram_glyph(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && !is_diagram_glyph(chars[i]) {
            i += 1;
        }
        chars[start..i].reverse();
    }
    chars.into_iter().collect()
}

fn mirror_vertical_glyphs(line: &str) -> String {
    line.chars()
        .map(|ch| match ch {
            '┌' => '└',
            '┐' => '┘',
            '└' => '┌',
            '┘' => '┐',
            '┬' => '┴',
            '┴' => '┬',
            '▼' => '▲',
            '▲' => '▼',
            other => other,
        })
        .collect()
}
