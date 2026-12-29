//! Key-order-independent structural comparison for JSON and YAML.

use std::path::Path;

use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructKind {
    Added,
    Removed,
    Changed,
    TypeChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructChange {
    pub path: String,
    pub kind: StructKind,
    pub left: Option<String>,
    pub right: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructFormat {
    Json,
    Jsonl,
    Yaml,
    Toml,
}

pub fn detect_struct_format(path: Option<&Path>, text: &str) -> Option<StructFormat> {
    if let Some(p) = path
        && let Some(ext) = p.extension().and_then(|e| e.to_str())
    {
        match ext.to_ascii_lowercase().as_str() {
            "json" | "jsonc" => return Some(StructFormat::Json),
            "jsonl" | "ndjson" => return Some(StructFormat::Jsonl),
            "yaml" | "yml" => return Some(StructFormat::Yaml),
            "toml" => return Some(StructFormat::Toml),
            _ => {}
        }
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && serde_json::from_str::<Value>(trimmed).is_ok()
    {
        return Some(StructFormat::Json);
    }
    if serde_yaml_ng::from_str::<serde_yaml_ng::Value>(trimmed)
        .ok()
        .is_some_and(|v| {
            matches!(
                v,
                serde_yaml_ng::Value::Mapping(_) | serde_yaml_ng::Value::Sequence(_)
            )
        })
    {
        return Some(StructFormat::Yaml);
    }
    None
}

pub fn parse_structured(text: &str, format: StructFormat) -> Result<Value, String> {
    match format {
        StructFormat::Json => serde_json::from_str(text).map_err(|e| format!("JSON: {e}")),
        StructFormat::Jsonl => parse_jsonl(text),
        StructFormat::Yaml => {
            let y: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(text).map_err(|e| format!("YAML: {e}"))?;
            yaml_to_json(y)
        }
        StructFormat::Toml => {
            let t: toml::Value = toml::from_str(text).map_err(|e| format!("TOML: {e}"))?;
            toml_to_json(t)
        }
    }
}

fn parse_jsonl(text: &str) -> Result<Value, String> {
    let mut items = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: Value =
            serde_json::from_str(line).map_err(|e| format!("JSONL line {}: {e}", i + 1))?;
        items.push(v);
    }
    Ok(Value::Array(items))
}

fn yaml_to_json(v: serde_yaml_ng::Value) -> Result<Value, String> {
    match v {
        serde_yaml_ng::Value::Null => Ok(Value::Null),
        serde_yaml_ng::Value::Bool(b) => Ok(Value::Bool(b)),
        serde_yaml_ng::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(Value::Number(i.into()))
            } else if let Some(u) = n.as_u64() {
                Ok(Value::Number(u.into()))
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f)
                    .map(Value::Number)
                    .ok_or_else(|| "YAML: non-finite number".to_string())
            } else {
                Err("YAML: unsupported number".to_string())
            }
        }
        serde_yaml_ng::Value::String(s) => Ok(Value::String(s)),
        serde_yaml_ng::Value::Sequence(seq) => {
            let mut out = Vec::with_capacity(seq.len());
            for item in seq {
                out.push(yaml_to_json(item)?);
            }
            Ok(Value::Array(out))
        }
        serde_yaml_ng::Value::Mapping(map) => {
            let mut obj = Map::new();
            for (k, val) in map {
                obj.insert(yaml_key_string(k)?, yaml_to_json(val)?);
            }
            Ok(Value::Object(obj))
        }
        serde_yaml_ng::Value::Tagged(tagged) => yaml_to_json(tagged.value),
    }
}

fn yaml_key_string(k: serde_yaml_ng::Value) -> Result<String, String> {
    match k {
        serde_yaml_ng::Value::String(s) => Ok(s),
        serde_yaml_ng::Value::Bool(b) => Ok(b.to_string()),
        serde_yaml_ng::Value::Number(n) => Ok(n.to_string()),
        serde_yaml_ng::Value::Null => Ok("null".to_string()),
        other => serde_yaml_ng::to_string(&other)
            .map(|s| s.trim().to_string())
            .map_err(|e| format!("YAML key: {e}")),
    }
}

fn toml_to_json(v: toml::Value) -> Result<Value, String> {
    match v {
        toml::Value::String(s) => Ok(Value::String(s)),
        toml::Value::Integer(i) => Ok(Value::Number(i.into())),
        toml::Value::Float(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .ok_or_else(|| "TOML: non-finite number".to_string()),
        toml::Value::Boolean(b) => Ok(Value::Bool(b)),
        toml::Value::Datetime(d) => Ok(Value::String(d.to_string())),
        toml::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(toml_to_json(item)?);
            }
            Ok(Value::Array(out))
        }
        toml::Value::Table(table) => {
            let mut obj = Map::new();
            for (k, val) in table {
                obj.insert(k, toml_to_json(val)?);
            }
            Ok(Value::Object(obj))
        }
    }
}

pub fn structural_diff(left: &Value, right: &Value) -> Vec<StructChange> {
    let mut out = Vec::new();
    walk("$", left, right, &mut out);
    out
}

pub fn structurally_equal(left: &Value, right: &Value) -> bool {
    structural_diff(left, right).is_empty()
}

fn walk(path: &str, left: &Value, right: &Value, out: &mut Vec<StructChange>) {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                let child = join_path(path, key);
                match (a.get(key), b.get(key)) {
                    (Some(lv), Some(rv)) => walk(&child, lv, rv, out),
                    (Some(lv), None) => out.push(StructChange {
                        path: child,
                        kind: StructKind::Removed,
                        left: Some(compact(lv)),
                        right: None,
                    }),
                    (None, Some(rv)) => out.push(StructChange {
                        path: child,
                        kind: StructKind::Added,
                        left: None,
                        right: Some(compact(rv)),
                    }),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            let n = a.len().max(b.len());
            for i in 0..n {
                let child = format!("{path}[{i}]");
                match (a.get(i), b.get(i)) {
                    (Some(lv), Some(rv)) => walk(&child, lv, rv, out),
                    (Some(lv), None) => out.push(StructChange {
                        path: child,
                        kind: StructKind::Removed,
                        left: Some(compact(lv)),
                        right: None,
                    }),
                    (None, Some(rv)) => out.push(StructChange {
                        path: child,
                        kind: StructKind::Added,
                        left: None,
                        right: Some(compact(rv)),
                    }),
                    (None, None) => {}
                }
            }
        }
        (l, r) if l == r => {}
        (l, r) if type_name(l) != type_name(r) => out.push(StructChange {
            path: path.to_string(),
            kind: StructKind::TypeChanged,
            left: Some(compact(l)),
            right: Some(compact(r)),
        }),
        (l, r) => out.push(StructChange {
            path: path.to_string(),
            kind: StructKind::Changed,
            left: Some(compact(l)),
            right: Some(compact(r)),
        }),
    }
}

fn join_path(base: &str, key: &str) -> String {
    if key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        format!("{base}.{key}")
    } else {
        format!(
            "{base}[{}]",
            serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""))
        )
    }
}

fn compact(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 120 {
        let clipped: String = s.chars().take(117).collect();
        format!("{clipped}...")
    } else {
        s
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub fn format_change_line(change: &StructChange) -> String {
    match change.kind {
        StructKind::Added => format!(
            "+ {} = {}",
            change.path,
            change.right.as_deref().unwrap_or("")
        ),
        StructKind::Removed => format!(
            "- {} = {}",
            change.path,
            change.left.as_deref().unwrap_or("")
        ),
        StructKind::Changed | StructKind::TypeChanged => format!(
            "~ {} : {} -> {}",
            change.path,
            change.left.as_deref().unwrap_or(""),
            change.right.as_deref().unwrap_or("")
        ),
    }
}

pub fn compare_texts(
    left: &str,
    right: &str,
    left_path: Option<&Path>,
    right_path: Option<&Path>,
) -> Result<Option<Vec<StructChange>>, String> {
    let lf = detect_struct_format(left_path, left);
    let rf = detect_struct_format(right_path, right);
    let (Some(lf), Some(rf)) = (lf, rf) else {
        return Ok(None);
    };
    if !compatible(lf, rf) {
        return Ok(None);
    }
    let lv = parse_structured(left, lf)?;
    let rv = parse_structured(right, rf)?;
    Ok(Some(structural_diff(&lv, &rv)))
}

fn compatible(a: StructFormat, b: StructFormat) -> bool {
    matches!(
        (a, b),
        (StructFormat::Json, StructFormat::Json)
            | (StructFormat::Jsonl, StructFormat::Jsonl)
            | (StructFormat::Yaml, StructFormat::Yaml)
            | (StructFormat::Toml, StructFormat::Toml)
            | (StructFormat::Json, StructFormat::Yaml)
            | (StructFormat::Yaml, StructFormat::Json)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_key_order_is_ignored() {
        let a = parse_structured(r#"{"b":2,"a":1}"#, StructFormat::Json).unwrap();
        let b = parse_structured(r#"{"a":1,"b":2}"#, StructFormat::Json).unwrap();
        assert!(structurally_equal(&a, &b));
    }

    #[test]
    fn json_value_change_is_reported() {
        let a = parse_structured(r#"{"a":1}"#, StructFormat::Json).unwrap();
        let b = parse_structured(r#"{"a":2}"#, StructFormat::Json).unwrap();
        let d = structural_diff(&a, &b);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].path, "$.a");
        assert_eq!(d[0].kind, StructKind::Changed);
    }

    #[test]
    fn yaml_key_order_is_ignored() {
        let a = parse_structured("b: 2\na: 1\n", StructFormat::Yaml).unwrap();
        let b = parse_structured("a: 1\nb: 2\n", StructFormat::Yaml).unwrap();
        assert!(structurally_equal(&a, &b));
    }
}
