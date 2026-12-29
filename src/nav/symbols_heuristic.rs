//! Heuristic outline scanner used only when Tree-sitter cannot parse.
//!
//! This is not the primary outline backend. Callers must label results as
//! [`super::OutlineBackend::Heuristic`].

use super::super::limits::MAX_SYMBOLS;
use super::{Symbol, SymbolLang};

pub fn extract_symbols(lang: SymbolLang, source: &str) -> Vec<Symbol> {
    let mut symbols = match lang {
        SymbolLang::Rust => extract_rust(source),
        SymbolLang::Python => extract_python(source),
        SymbolLang::JavaScript => extract_js(source),
        SymbolLang::Go => extract_go(source),
    };
    symbols.truncate(MAX_SYMBOLS);
    symbols
}

struct Scan<'a> {
    src: &'a str,
    b: &'a [u8],
    i: usize,
    line: usize,
    col: usize,
}

impl<'a> Scan<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            b: src.as_bytes(),
            i: 0,
            line: 1,
            col: 1,
        }
    }

    fn eof(&self) -> bool {
        self.i >= self.b.len()
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn peek_at(&self, off: usize) -> Option<u8> {
        self.b.get(self.i + off).copied()
    }

    fn starts_with(&self, s: &str) -> bool {
        self.src[self.i..].starts_with(s)
    }

    fn bump(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.i += 1;
        if c == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.bump();
        }
    }

    fn skip_line_comment(&mut self) {
        while let Some(c) = self.peek() {
            self.bump();
            if c == b'\n' {
                break;
            }
        }
    }

    fn skip_block_comment(&mut self) {
        self.bump();
        self.bump();
        while !self.eof() {
            if self.peek() == Some(b'*') && self.peek_at(1) == Some(b'/') {
                self.bump();
                self.bump();
                break;
            }
            self.bump();
        }
    }

    fn skip_string(&mut self, quote: u8) {
        self.bump();
        while let Some(c) = self.peek() {
            if c == b'\\' {
                self.bump();
                self.bump();
                continue;
            }
            self.bump();
            if c == quote {
                break;
            }
        }
    }
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b'$'
}

fn is_ident(c: u8) -> bool {
    is_ident_start(c) || c.is_ascii_digit()
}

fn read_ident(scan: &mut Scan<'_>) -> Option<(String, usize, usize)> {
    let c = scan.peek()?;
    if !is_ident_start(c) {
        return None;
    }
    let line = scan.line;
    let col = scan.col;
    let start = scan.i;
    scan.bump();
    while scan.peek().is_some_and(is_ident) {
        scan.bump();
    }
    Some((scan.src[start..scan.i].to_string(), line, col))
}

fn skip_rust_raw_string(scan: &mut Scan<'_>) -> bool {
    if scan.peek() != Some(b'r') {
        return false;
    }
    let mut hashes = 0usize;
    let mut j = 1usize;
    while scan.peek_at(j) == Some(b'#') {
        hashes += 1;
        j += 1;
    }
    if scan.peek_at(j) != Some(b'"') {
        return false;
    }
    for _ in 0..=j {
        scan.bump();
    }
    loop {
        if scan.eof() {
            break;
        }
        if scan.peek() == Some(b'"') {
            let mut ok = true;
            for k in 1..=hashes {
                if scan.peek_at(k) != Some(b'#') {
                    ok = false;
                    break;
                }
            }
            if ok {
                for _ in 0..=hashes {
                    scan.bump();
                }
                break;
            }
        }
        scan.bump();
    }
    true
}

fn skip_rust_char_or_lifetime(scan: &mut Scan<'_>) {
    scan.bump();
    if scan.peek() == Some(b'\\') {
        scan.bump();
        scan.bump();
        if scan.peek() == Some(b'\'') {
            scan.bump();
        }
        return;
    }
    if scan.peek().is_some_and(is_ident_start) {
        while scan.peek().is_some_and(is_ident) {
            scan.bump();
        }
        if scan.peek() == Some(b'\'') {
            scan.bump();
        }
        return;
    }
    if scan.peek() == Some(b'\'') {
        scan.bump();
        return;
    }
    scan.bump();
    if scan.peek() == Some(b'\'') {
        scan.bump();
    }
}

fn extract_rust(source: &str) -> Vec<Symbol> {
    let mut scan = Scan::new(source);
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut pending_impl: Option<String> = None;

    while !scan.eof() && out.len() < MAX_SYMBOLS {
        match scan.peek() {
            Some(b'/') if scan.peek_at(1) == Some(b'/') => {
                scan.skip_line_comment();
                continue;
            }
            Some(b'/') if scan.peek_at(1) == Some(b'*') => {
                scan.skip_block_comment();
                continue;
            }
            Some(b'"') => {
                scan.skip_string(b'"');
                continue;
            }
            Some(b'r') if skip_rust_raw_string(&mut scan) => continue,
            Some(b'\'') => {
                skip_rust_char_or_lifetime(&mut scan);
                continue;
            }
            Some(b'{') => {
                scan.bump();
                depth += 1;
                continue;
            }
            Some(b'}') => {
                scan.bump();
                depth = depth.saturating_sub(1);
                continue;
            }
            Some(c) if is_ident_start(c) => {
                let Some((word, line, col)) = read_ident(&mut scan) else {
                    continue;
                };
                match word.as_str() {
                    "fn" => {
                        scan.skip_ws();
                        if let Some((name, _, _)) = read_ident(&mut scan) {
                            out.push(Symbol {
                                kind: "function_item",
                                name,
                                line,
                                column: col,
                                depth,
                                detail: pending_impl.clone().unwrap_or_default(),
                            });
                        }
                    }
                    "struct" => push_named(&mut scan, &mut out, "struct_item", line, col, depth),
                    "enum" => push_named(&mut scan, &mut out, "enum_item", line, col, depth),
                    "trait" => push_named(&mut scan, &mut out, "trait_item", line, col, depth),
                    "mod" => push_named(&mut scan, &mut out, "mod_item", line, col, depth),
                    "type" => push_named(&mut scan, &mut out, "type_item", line, col, depth),
                    "const" => push_named(&mut scan, &mut out, "const_item", line, col, depth),
                    "static" => {
                        scan.skip_ws();
                        if scan.starts_with("mut") && scan.peek_at(3).is_none_or(|c| !is_ident(c)) {
                            read_ident(&mut scan);
                        }
                        push_named(&mut scan, &mut out, "static_item", line, col, depth);
                    }
                    "impl" => {
                        let detail = read_impl_detail(&mut scan);
                        pending_impl = Some(detail.clone());
                        out.push(Symbol {
                            kind: "impl_item",
                            name: detail,
                            line,
                            column: col,
                            depth,
                            detail: String::new(),
                        });
                    }
                    "macro_rules" => {
                        scan.skip_ws();
                        if scan.peek() == Some(b'!') {
                            scan.bump();
                            scan.skip_ws();
                            if let Some((name, _, _)) = read_ident(&mut scan) {
                                out.push(Symbol {
                                    kind: "macro_definition",
                                    name,
                                    line,
                                    column: col,
                                    depth,
                                    detail: String::new(),
                                });
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            _ => {
                scan.bump();
            }
        }
    }
    out
}

fn push_named(
    scan: &mut Scan<'_>,
    out: &mut Vec<Symbol>,
    kind: &'static str,
    line: usize,
    col: usize,
    depth: usize,
) {
    scan.skip_ws();
    if let Some((name, _, _)) = read_ident(scan) {
        out.push(Symbol {
            kind,
            name,
            line,
            column: col,
            depth,
            detail: String::new(),
        });
    }
}

fn read_impl_detail(scan: &mut Scan<'_>) -> String {
    scan.skip_ws();
    let start = scan.i;
    let mut depth_angle = 0i32;
    while !scan.eof() {
        match scan.peek() {
            Some(b'{') if depth_angle == 0 => break,
            Some(b'<') => {
                depth_angle += 1;
                scan.bump();
            }
            Some(b'>') => {
                depth_angle -= 1;
                scan.bump();
            }
            Some(b'"') => scan.skip_string(b'"'),
            Some(_) => {
                scan.bump();
            }
            None => break,
        }
        if scan.i - start > 120 {
            break;
        }
    }
    scan.src[start..scan.i].trim().to_string()
}

fn extract_python(source: &str) -> Vec<Symbol> {
    let mut out = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for (idx, raw) in source.lines().enumerate() {
        if out.len() >= MAX_SYMBOLS {
            break;
        }
        let line_no = idx + 1;
        if raw.trim().is_empty() || raw.trim_start().starts_with('#') {
            continue;
        }
        let indent = raw.chars().take_while(|c| *c == ' ' || *c == '\t').count();
        while stack.last().is_some_and(|(ind, _)| indent <= *ind) {
            stack.pop();
        }
        let depth = stack.len();
        let trimmed = raw.trim_start();
        let (kind, rest) = if let Some(r) = trimmed.strip_prefix("async def ") {
            ("function_definition", r)
        } else if let Some(r) = trimmed.strip_prefix("def ") {
            ("function_definition", r)
        } else if let Some(r) = trimmed.strip_prefix("class ") {
            ("class_definition", r)
        } else {
            continue;
        };
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if name.is_empty() {
            continue;
        }
        let column = raw.find(&name).map(|i| i + 1).unwrap_or(1);
        out.push(Symbol {
            kind,
            name,
            line: line_no,
            column,
            depth,
            detail: String::new(),
        });
        stack.push((indent, depth));
    }
    out
}

fn skip_js_template(scan: &mut Scan<'_>) {
    scan.bump();
    while let Some(c) = scan.peek() {
        if c == b'\\' {
            scan.bump();
            scan.bump();
            continue;
        }
        if c == b'`' {
            scan.bump();
            break;
        }
        if c == b'$' && scan.peek_at(1) == Some(b'{') {
            scan.bump();
            scan.bump();
            let mut depth = 1i32;
            while !scan.eof() && depth > 0 {
                match scan.peek() {
                    Some(b'{') => {
                        depth += 1;
                        scan.bump();
                    }
                    Some(b'}') => {
                        depth -= 1;
                        scan.bump();
                    }
                    Some(b'"') => scan.skip_string(b'"'),
                    Some(b'\'') => scan.skip_string(b'\''),
                    Some(b'`') => skip_js_template(scan),
                    _ => {
                        scan.bump();
                    }
                }
            }
            continue;
        }
        scan.bump();
    }
}

fn extract_js(source: &str) -> Vec<Symbol> {
    let mut scan = Scan::new(source);
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut class_depth: Option<usize> = None;

    while !scan.eof() && out.len() < MAX_SYMBOLS {
        match scan.peek() {
            Some(b'/') if scan.peek_at(1) == Some(b'/') => {
                scan.skip_line_comment();
                continue;
            }
            Some(b'/') if scan.peek_at(1) == Some(b'*') => {
                scan.skip_block_comment();
                continue;
            }
            Some(b'"') => {
                scan.skip_string(b'"');
                continue;
            }
            Some(b'\'') => {
                scan.skip_string(b'\'');
                continue;
            }
            Some(b'`') => {
                skip_js_template(&mut scan);
                continue;
            }
            Some(b'{') => {
                scan.bump();
                depth += 1;
                continue;
            }
            Some(b'}') => {
                scan.bump();
                depth = depth.saturating_sub(1);
                if class_depth == Some(depth) {
                    class_depth = None;
                }
                continue;
            }
            Some(c) if is_ident_start(c) => {
                let Some((word, line, col)) = read_ident(&mut scan) else {
                    continue;
                };
                match word.as_str() {
                    "function" => {
                        scan.skip_ws();
                        if scan.peek() == Some(b'*') {
                            scan.bump();
                            scan.skip_ws();
                        }
                        if let Some((name, _, _)) = read_ident(&mut scan) {
                            out.push(Symbol {
                                kind: "function_declaration",
                                name,
                                line,
                                column: col,
                                depth,
                                detail: String::new(),
                            });
                        }
                    }
                    "class" => {
                        scan.skip_ws();
                        if let Some((name, _, _)) = read_ident(&mut scan) {
                            out.push(Symbol {
                                kind: "class_declaration",
                                name,
                                line,
                                column: col,
                                depth,
                                detail: String::new(),
                            });
                            class_depth = Some(depth);
                        }
                    }
                    "async" | "export" | "default" | "static" | "get" | "set" => {}
                    _ => {
                        if matches!(word.as_str(), "const" | "let" | "var") {
                            scan.skip_ws();
                            if let Some((name, nline, ncol)) = read_ident(&mut scan) {
                                scan.skip_ws();
                                if scan.peek() == Some(b'=') {
                                    scan.bump();
                                    scan.skip_ws();
                                    let is_fn = scan.starts_with("function")
                                        || scan.starts_with("async")
                                        || scan.peek() == Some(b'(')
                                        || looks_arrow_ahead(&scan);
                                    if is_fn {
                                        out.push(Symbol {
                                            kind: "lexical_declaration",
                                            name,
                                            line: nline,
                                            column: ncol,
                                            depth,
                                            detail: String::new(),
                                        });
                                    }
                                }
                            }
                        } else if class_depth.is_some() && depth == class_depth.unwrap() + 1 {
                            scan.skip_ws();
                            if scan.peek() == Some(b'(') || word == "constructor" {
                                out.push(Symbol {
                                    kind: "method_definition",
                                    name: word,
                                    line,
                                    column: col,
                                    depth,
                                    detail: String::new(),
                                });
                            }
                        }
                    }
                }
                continue;
            }
            _ => {
                scan.bump();
            }
        }
    }
    out
}

fn looks_arrow_ahead(scan: &Scan<'_>) -> bool {
    let rest = &scan.src[scan.i..];
    let head: String = rest.chars().take(80).collect();
    head.contains("=>")
}

fn extract_go(source: &str) -> Vec<Symbol> {
    let mut scan = Scan::new(source);
    let mut out = Vec::new();
    let mut depth = 0usize;

    while !scan.eof() && out.len() < MAX_SYMBOLS {
        match scan.peek() {
            Some(b'/') if scan.peek_at(1) == Some(b'/') => {
                scan.skip_line_comment();
                continue;
            }
            Some(b'/') if scan.peek_at(1) == Some(b'*') => {
                scan.skip_block_comment();
                continue;
            }
            Some(b'"') => {
                scan.skip_string(b'"');
                continue;
            }
            Some(b'\'') => {
                scan.skip_string(b'\'');
                continue;
            }
            Some(b'`') => {
                scan.skip_string(b'`');
                continue;
            }
            Some(b'{') => {
                scan.bump();
                depth += 1;
                continue;
            }
            Some(b'}') => {
                scan.bump();
                depth = depth.saturating_sub(1);
                continue;
            }
            Some(c) if is_ident_start(c) => {
                let Some((word, line, col)) = read_ident(&mut scan) else {
                    continue;
                };
                if depth != 0 {
                    continue;
                }
                match word.as_str() {
                    "func" => {
                        scan.skip_ws();
                        let mut detail = String::new();
                        if scan.peek() == Some(b'(') {
                            let start = scan.i;
                            let mut d = 0i32;
                            while !scan.eof() {
                                match scan.peek() {
                                    Some(b'(') => {
                                        d += 1;
                                        scan.bump();
                                    }
                                    Some(b')') => {
                                        d -= 1;
                                        scan.bump();
                                        if d == 0 {
                                            break;
                                        }
                                    }
                                    _ => {
                                        scan.bump();
                                    }
                                }
                            }
                            detail = scan.src[start..scan.i].trim().to_string();
                            scan.skip_ws();
                        }
                        if let Some((name, _, _)) = read_ident(&mut scan) {
                            out.push(Symbol {
                                kind: if detail.is_empty() {
                                    "function_declaration"
                                } else {
                                    "method_declaration"
                                },
                                name,
                                line,
                                column: col,
                                depth,
                                detail,
                            });
                        }
                    }
                    "type" => {
                        scan.skip_ws();
                        if let Some((name, _, _)) = read_ident(&mut scan) {
                            scan.skip_ws();
                            let detail = if scan.starts_with("struct") {
                                "struct".into()
                            } else if scan.starts_with("interface") {
                                "interface".into()
                            } else {
                                String::new()
                            };
                            out.push(Symbol {
                                kind: "type_spec",
                                name,
                                line,
                                column: col,
                                depth,
                                detail,
                            });
                        }
                    }
                    _ => {}
                }
                continue;
            }
            _ => {
                scan.bump();
            }
        }
    }
    out
}
