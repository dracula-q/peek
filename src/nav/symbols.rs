//! Code outline for Rust, Python, JavaScript and Go.
//!
//! Primary extraction uses the Tree-sitter 0.25 grammars (`tree-sitter-rust`,
//! `tree-sitter-python`, `tree-sitter-javascript`, `tree-sitter-go`, and
//! `tree-sitter-typescript` for `.ts` / `.tsx`). Parsers are created on the
//! first outline request, never at process start. The line scanner in
//! `symbols_heuristic` runs only when Tree-sitter cannot produce a tree and is
//! reported as [`OutlineBackend::Heuristic`].

use std::cell::RefCell;
use std::path::Path;
use std::time::{Duration, Instant};

use tree_sitter::{Language, Node, ParseOptions, ParseState, Parser, Tree};

use super::limits::{MAX_SYMBOL_FILE_BYTES, MAX_SYMBOLS};
use super::pathutil::read_capped;

#[path = "symbols_heuristic.rs"]
mod heuristic;

const PARSE_BUDGET: Duration = Duration::from_millis(1500);

thread_local! {
    static PARSER: RefCell<Parser> = RefCell::new(Parser::new());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolLang {
    Rust,
    Python,
    JavaScript,
    Go,
}

impl SymbolLang {
    pub fn label(self) -> &'static str {
        match self {
            SymbolLang::Rust => "rust",
            SymbolLang::Python => "python",
            SymbolLang::JavaScript => "javascript",
            SymbolLang::Go => "go",
        }
    }
}

/// Which extractor produced an outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineBackend {
    TreeSitter,
    Heuristic,
}

impl OutlineBackend {
    pub fn label(self) -> &'static str {
        match self {
            OutlineBackend::TreeSitter => "tree-sitter",
            OutlineBackend::Heuristic => "heuristic",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// Tree-sitter grammar node kind.
    pub kind: &'static str,
    pub name: String,
    /// 1-based line.
    pub line: usize,
    /// 1-based column.
    pub column: usize,
    pub depth: usize,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outline {
    pub symbols: Vec<Symbol>,
    pub backend: OutlineBackend,
}

#[derive(Clone, Copy)]
enum Grammar {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Go,
}

impl Grammar {
    fn language(self) -> Language {
        match self {
            Grammar::Rust => tree_sitter_rust::LANGUAGE.into(),
            Grammar::Python => tree_sitter_python::LANGUAGE.into(),
            Grammar::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Grammar::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Grammar::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Grammar::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }

    fn fallback_lang(self) -> SymbolLang {
        match self {
            Grammar::Rust => SymbolLang::Rust,
            Grammar::Python => SymbolLang::Python,
            Grammar::JavaScript | Grammar::TypeScript | Grammar::Tsx => SymbolLang::JavaScript,
            Grammar::Go => SymbolLang::Go,
        }
    }
}

pub fn language_for_path(path: &Path) -> Option<SymbolLang> {
    grammar_for_path(path).map(Grammar::fallback_lang)
}

fn grammar_for_path(path: &Path) -> Option<Grammar> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => Grammar::Rust,
        "py" | "pyi" => Grammar::Python,
        "js" | "jsx" | "mjs" | "cjs" => Grammar::JavaScript,
        "ts" => Grammar::TypeScript,
        "tsx" => Grammar::Tsx,
        "go" => Grammar::Go,
        _ => return None,
    })
}

fn grammar_for_lang(lang: SymbolLang) -> Grammar {
    match lang {
        SymbolLang::Rust => Grammar::Rust,
        SymbolLang::Python => Grammar::Python,
        SymbolLang::JavaScript => Grammar::JavaScript,
        SymbolLang::Go => Grammar::Go,
    }
}

pub fn extract_symbols_from_path(path: &Path) -> Result<Vec<Symbol>, String> {
    Ok(extract_outline_from_path(path)?.symbols)
}

pub fn extract_outline_from_path(path: &Path) -> Result<Outline, String> {
    let Some(grammar) = grammar_for_path(path) else {
        return Err("outline supports Rust, Python, JavaScript and Go".into());
    };
    let meta = std::fs::metadata(path).map_err(|e| format!("outline failed: {e}"))?;
    if meta.len() > MAX_SYMBOL_FILE_BYTES {
        return Err(format!(
            "file exceeds outline limit ({} bytes)",
            MAX_SYMBOL_FILE_BYTES
        ));
    }
    let cap = MAX_SYMBOL_FILE_BYTES as usize;
    let (bytes, truncated) = read_capped(path, cap).map_err(|e| format!("outline failed: {e}"))?;
    if truncated {
        return Err("file exceeds outline limit".into());
    }
    let source =
        String::from_utf8(bytes).map_err(|_| "outline requires UTF-8 source".to_string())?;
    Ok(extract_outline_with_grammar(grammar, &source))
}

pub fn extract_symbols(lang: SymbolLang, source: &str) -> Vec<Symbol> {
    extract_outline(lang, source).symbols
}

pub fn extract_outline(lang: SymbolLang, source: &str) -> Outline {
    extract_outline_with_grammar(grammar_for_lang(lang), source)
}

/// Heuristic scanner kept as a separately labeled fallback.
pub fn extract_symbols_heuristic(lang: SymbolLang, source: &str) -> Vec<Symbol> {
    heuristic::extract_symbols(lang, source)
}

fn extract_outline_with_grammar(grammar: Grammar, source: &str) -> Outline {
    if let Some(symbols) = parse_with_tree_sitter(grammar, source) {
        return Outline {
            symbols,
            backend: OutlineBackend::TreeSitter,
        };
    }
    Outline {
        symbols: heuristic::extract_symbols(grammar.fallback_lang(), source),
        backend: OutlineBackend::Heuristic,
    }
}

fn parse_with_tree_sitter(grammar: Grammar, source: &str) -> Option<Vec<Symbol>> {
    let tree = parse_tree(grammar, source)?;
    let mut symbols = Vec::new();
    collect_symbols(
        tree.root_node(),
        source.as_bytes(),
        grammar,
        0,
        &mut symbols,
    );
    symbols.truncate(MAX_SYMBOLS);
    Some(symbols)
}

fn parse_tree(grammar: Grammar, source: &str) -> Option<Tree> {
    let language = grammar.language();
    PARSER.with(|cell| {
        let mut parser = cell.borrow_mut();
        parser.set_language(&language).ok()?;
        let bytes = source.as_bytes();
        let len = bytes.len();
        let started = Instant::now();
        let mut progress = |_: &ParseState| started.elapsed() > PARSE_BUDGET;
        let options = ParseOptions::new().progress_callback(&mut progress);
        parser.parse_with_options(
            &mut |offset, _| {
                if offset < len { &bytes[offset..] } else { &[] }
            },
            None,
            Some(options),
        )
    })
}

fn collect_symbols(
    node: Node<'_>,
    source: &[u8],
    grammar: Grammar,
    depth: usize,
    out: &mut Vec<Symbol>,
) {
    if out.len() >= MAX_SYMBOLS {
        return;
    }
    let emitted = if let Some(symbol) = symbol_from_node(node, source, grammar, depth) {
        out.push(symbol);
        true
    } else {
        false
    };
    let child_depth = if emitted { depth + 1 } else { depth };
    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
    for child in children {
        collect_symbols(child, source, grammar, child_depth, out);
        if out.len() >= MAX_SYMBOLS {
            return;
        }
    }
}

fn symbol_from_node(
    node: Node<'_>,
    source: &[u8],
    grammar: Grammar,
    depth: usize,
) -> Option<Symbol> {
    match grammar {
        Grammar::Rust => rust_symbol(node, source, depth),
        Grammar::Python => python_symbol(node, source, depth),
        Grammar::JavaScript | Grammar::TypeScript | Grammar::Tsx => {
            js_symbol(node, source, grammar, depth)
        }
        Grammar::Go => go_symbol(node, source, depth),
    }
}

fn rust_symbol(node: Node<'_>, source: &[u8], depth: usize) -> Option<Symbol> {
    let kind = node.kind();
    match kind {
        "function_item" | "struct_item" | "enum_item" | "union_item" | "trait_item"
        | "mod_item" | "type_item" | "const_item" | "static_item" | "macro_definition" => {
            named_symbol(node, source, kind_static(kind)?, depth, String::new())
        }
        "impl_item" => {
            let ty = node_text(node.child_by_field_name("type")?, source)?;
            let name = if let Some(tr) = node.child_by_field_name("trait") {
                let trait_name = node_text(tr, source)?;
                format!("{trait_name} for {ty}")
            } else {
                ty.to_string()
            };
            Some(symbol_at(node, "impl_item", name, depth, String::new()))
        }
        _ => None,
    }
}

fn python_symbol(node: Node<'_>, source: &[u8], depth: usize) -> Option<Symbol> {
    match node.kind() {
        "function_definition" => {
            named_symbol(node, source, "function_definition", depth, String::new())
        }
        "class_definition" => named_symbol(node, source, "class_definition", depth, String::new()),
        _ => None,
    }
}

fn js_symbol(node: Node<'_>, source: &[u8], grammar: Grammar, depth: usize) -> Option<Symbol> {
    let kind = node.kind();
    match kind {
        "function_declaration"
        | "generator_function_declaration"
        | "class_declaration"
        | "class"
        | "method_definition"
        | "function_signature"
        | "method_signature"
        | "abstract_method_signature" => {
            named_symbol(node, source, kind_static(kind)?, depth, String::new())
        }
        "interface_declaration" | "type_alias_declaration" | "enum_declaration"
            if matches!(grammar, Grammar::TypeScript | Grammar::Tsx) =>
        {
            named_symbol(node, source, kind_static(kind)?, depth, String::new())
        }
        "lexical_declaration" | "variable_declaration" => {
            function_binding(node, source, kind_static(kind)?, depth)
        }
        _ => None,
    }
}

fn go_symbol(node: Node<'_>, source: &[u8], depth: usize) -> Option<Symbol> {
    match node.kind() {
        "function_declaration" => {
            named_symbol(node, source, "function_declaration", depth, String::new())
        }
        "method_declaration" => {
            let detail = node
                .child_by_field_name("receiver")
                .and_then(|n| node_text(n, source))
                .unwrap_or("")
                .to_string();
            named_symbol(node, source, "method_declaration", depth, detail)
        }
        "type_spec" => {
            let detail = node
                .child_by_field_name("type")
                .map(|n| match n.kind() {
                    "struct_type" => "struct",
                    "interface_type" => "interface",
                    _ => "",
                })
                .unwrap_or("")
                .to_string();
            named_symbol(node, source, "type_spec", depth, detail)
        }
        _ => None,
    }
}

fn function_binding(
    node: Node<'_>,
    source: &[u8],
    kind: &'static str,
    depth: usize,
) -> Option<Symbol> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() != "variable_declarator" {
            continue;
        }
        let Some(value) = child.child_by_field_name("value") else {
            continue;
        };
        if !matches!(
            value.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        ) {
            continue;
        }
        let name_node = child.child_by_field_name("name")?;
        let name = node_text(name_node, source)?.to_string();
        if name.is_empty() {
            continue;
        }
        return Some(symbol_at(name_node, kind, name, depth, String::new()));
    }
    None
}

fn named_symbol(
    node: Node<'_>,
    source: &[u8],
    kind: &'static str,
    depth: usize,
    detail: String,
) -> Option<Symbol> {
    let name_node = node.child_by_field_name("name")?;
    let name = node_text(name_node, source)?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    Some(symbol_at(name_node, kind, name, depth, detail))
}

fn symbol_at(
    node: Node<'_>,
    kind: &'static str,
    name: String,
    depth: usize,
    detail: String,
) -> Symbol {
    let pos = node.start_position();
    Symbol {
        kind,
        name,
        line: pos.row + 1,
        column: pos.column + 1,
        depth,
        detail,
    }
}

fn node_text<'a>(node: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    node.utf8_text(source).ok()
}

fn kind_static(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "function_item" => "function_item",
        "struct_item" => "struct_item",
        "enum_item" => "enum_item",
        "union_item" => "union_item",
        "trait_item" => "trait_item",
        "mod_item" => "mod_item",
        "type_item" => "type_item",
        "const_item" => "const_item",
        "static_item" => "static_item",
        "macro_definition" => "macro_definition",
        "function_declaration" => "function_declaration",
        "generator_function_declaration" => "generator_function_declaration",
        "class_declaration" => "class_declaration",
        "class" => "class",
        "method_definition" => "method_definition",
        "function_signature" => "function_signature",
        "method_signature" => "method_signature",
        "abstract_method_signature" => "abstract_method_signature",
        "interface_declaration" => "interface_declaration",
        "type_alias_declaration" => "type_alias_declaration",
        "enum_declaration" => "enum_declaration",
        "lexical_declaration" => "lexical_declaration",
        "variable_declaration" => "variable_declaration",
        _ => return None,
    })
}
