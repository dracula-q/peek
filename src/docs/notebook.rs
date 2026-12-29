//! Jupyter notebook viewer model. Code is never executed.

use serde_json::Value;

use super::limits::{MAX_IMAGE_BYTES, MAX_NOTEBOOK_CELLS, MAX_NOTEBOOK_OUTPUT_CHARS};

#[derive(Debug, Clone)]
pub struct NotebookDoc {
    pub language: String,
    pub cells: Vec<NbCell>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NbCell {
    pub kind: NbCellKind,
    pub source: String,
    pub execution_count: Option<i64>,
    pub outputs: Vec<NbOutput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NbCellKind {
    Markdown,
    Code,
    Raw,
}

#[derive(Debug, Clone)]
pub enum NbOutput {
    Text(String),
    Error { title: String, traceback: String },
    Image { mime: String, bytes: Vec<u8> },
}

pub fn load_ipynb(bytes: &[u8]) -> Result<NotebookDoc, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "notebook не является UTF-8 JSON")?;
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("некорректный JSON notebook: {e}"))?;
    let language = value
        .pointer("/metadata/kernelspec/language")
        .or_else(|| value.pointer("/metadata/language_info/name"))
        .and_then(Value::as_str)
        .unwrap_or("python")
        .to_string();
    let cells_val = value
        .get("cells")
        .and_then(Value::as_array)
        .ok_or_else(|| "в notebook нет массива cells".to_string())?;
    let mut warning = None;
    let mut cells = Vec::new();
    for (idx, cell) in cells_val.iter().enumerate() {
        if idx >= MAX_NOTEBOOK_CELLS {
            warning = Some(format!("показаны первые {MAX_NOTEBOOK_CELLS} ячеек"));
            break;
        }
        cells.push(parse_cell(cell)?);
    }
    Ok(NotebookDoc {
        language,
        cells,
        warning,
    })
}

fn parse_cell(cell: &Value) -> Result<NbCell, String> {
    let kind = match cell
        .get("cell_type")
        .and_then(Value::as_str)
        .unwrap_or("raw")
    {
        "markdown" => NbCellKind::Markdown,
        "code" => NbCellKind::Code,
        _ => NbCellKind::Raw,
    };
    let source = join_source(cell.get("source"));
    let execution_count = cell.get("execution_count").and_then(Value::as_i64);
    let mut outputs = Vec::new();
    if let Some(arr) = cell.get("outputs").and_then(Value::as_array) {
        for out in arr {
            if let Some(parsed) = parse_output(out) {
                outputs.push(parsed);
            }
        }
    }
    Ok(NbCell {
        kind,
        source,
        execution_count,
        outputs,
    })
}

fn parse_output(out: &Value) -> Option<NbOutput> {
    let kind = out.get("output_type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "stream" => Some(NbOutput::Text(clip_output(&join_source(out.get("text"))))),
        "error" => {
            let ename = out.get("ename").and_then(Value::as_str).unwrap_or("Error");
            let evalue = out.get("evalue").and_then(Value::as_str).unwrap_or("");
            let traceback = out
                .get("traceback")
                .map(join_source_value)
                .unwrap_or_default();
            Some(NbOutput::Error {
                title: format!("{ename}: {evalue}"),
                traceback: clip_output(&strip_ansi(&traceback)),
            })
        }
        "execute_result" | "display_data" => {
            let data = out.get("data")?;
            if let Some(png) = data.get("image/png").and_then(Value::as_str) {
                if let Ok(bytes) = decode_b64(png) {
                    if bytes.len() <= MAX_IMAGE_BYTES {
                        return Some(NbOutput::Image {
                            mime: "image/png".into(),
                            bytes,
                        });
                    }
                }
            }
            if let Some(jpg) = data.get("image/jpeg").and_then(Value::as_str) {
                if let Ok(bytes) = decode_b64(jpg) {
                    if bytes.len() <= MAX_IMAGE_BYTES {
                        return Some(NbOutput::Image {
                            mime: "image/jpeg".into(),
                            bytes,
                        });
                    }
                }
            }
            if let Some(plain) = data.get("text/plain") {
                return Some(NbOutput::Text(clip_output(&join_source(Some(plain)))));
            }
            if let Some(md) = data.get("text/markdown") {
                return Some(NbOutput::Text(clip_output(&join_source(Some(md)))));
            }
            Some(NbOutput::Text(
                "[нетекстовый вывод сохранён в notebook]".into(),
            ))
        }
        _ => None,
    }
}

fn join_source(value: Option<&Value>) -> String {
    match value {
        Some(v) => join_source_value(v),
        None => String::new(),
    }
}

fn join_source_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(""),
        other => other.to_string(),
    }
}

fn decode_b64(input: &str) -> Result<Vec<u8>, String> {
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, cleaned)
        .map_err(|e| format!("base64: {e}"))
}

fn clip_output(text: &str) -> String {
    if text.chars().count() > MAX_NOTEBOOK_OUTPUT_CHARS {
        let mut t: String = text.chars().take(MAX_NOTEBOOK_OUTPUT_CHARS).collect();
        t.push_str("\n… вывод обрезан по лимиту");
        t
    } else {
        text.to_string()
    }
}

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

pub fn sample_ipynb() -> &'static str {
    r##"{
  "nbformat": 4,
  "nbformat_minor": 5,
  "metadata": {
    "kernelspec": { "language": "python", "name": "python3" }
  },
  "cells": [
    {
      "cell_type": "markdown",
      "metadata": {},
      "source": ["# Demo notebook\n", "Markdown cell with **text**.\n"]
    },
    {
      "cell_type": "code",
      "execution_count": 1,
      "metadata": {},
      "source": ["print('hello peek')\n"],
      "outputs": [
        {
          "output_type": "stream",
          "name": "stdout",
          "text": ["hello peek\n"]
        }
      ]
    }
  ]
}"##
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_markdown_code_and_saved_output() {
        let nb = load_ipynb(sample_ipynb().as_bytes()).unwrap();
        assert_eq!(nb.language, "python");
        assert_eq!(nb.cells.len(), 2);
        assert_eq!(nb.cells[0].kind, NbCellKind::Markdown);
        assert!(nb.cells[0].source.contains("Demo notebook"));
        assert_eq!(nb.cells[1].kind, NbCellKind::Code);
        assert!(matches!(&nb.cells[1].outputs[0], NbOutput::Text(t) if t.contains("hello peek")));
    }

    #[test]
    fn strips_ansi_from_traceback() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m"), "red");
    }
}
