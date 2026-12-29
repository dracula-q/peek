//! Interactive conversions between JSON, YAML, TOML and CSV.

use crate::format::Format;
use crate::viewers::csv::parser::{CsvData, format_csv_row};

use super::limits::{MAX_TRANSFORM_BYTES, MAX_TRANSFORM_PREVIEW_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    Json,
    Jsonl,
    Yaml,
    Toml,
    Csv,
    Tsv,
}

impl SourceFormat {
    pub fn from_peek(format: Format, tsv: bool) -> Option<Self> {
        match format {
            Format::Json => Some(SourceFormat::Json),
            Format::Jsonl => Some(SourceFormat::Jsonl),
            Format::Yaml => Some(SourceFormat::Yaml),
            Format::Toml => Some(SourceFormat::Toml),
            Format::Csv => Some(SourceFormat::Csv),
            Format::Tsv => Some(SourceFormat::Tsv),
            _ if tsv => Some(SourceFormat::Tsv),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SourceFormat::Json => "JSON",
            SourceFormat::Jsonl => "JSONL",
            SourceFormat::Yaml => "YAML",
            SourceFormat::Toml => "TOML",
            SourceFormat::Csv => "CSV",
            SourceFormat::Tsv => "TSV",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetFormat {
    JsonPretty,
    JsonMin,
    Yaml,
    Toml,
    Csv,
    Tsv,
    Jsonl,
}

impl TargetFormat {
    pub fn label(self) -> &'static str {
        match self {
            TargetFormat::JsonPretty => "JSON pretty",
            TargetFormat::JsonMin => "JSON minify",
            TargetFormat::Yaml => "YAML",
            TargetFormat::Toml => "TOML",
            TargetFormat::Csv => "CSV",
            TargetFormat::Tsv => "TSV",
            TargetFormat::Jsonl => "JSONL",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            TargetFormat::JsonPretty | TargetFormat::JsonMin => "json",
            TargetFormat::Yaml => "yaml",
            TargetFormat::Toml => "toml",
            TargetFormat::Csv => "csv",
            TargetFormat::Tsv => "tsv",
            TargetFormat::Jsonl => "jsonl",
        }
    }
}

pub fn targets_for(src: SourceFormat) -> Vec<TargetFormat> {
    match src {
        SourceFormat::Json | SourceFormat::Jsonl | SourceFormat::Yaml | SourceFormat::Toml => vec![
            TargetFormat::JsonPretty,
            TargetFormat::JsonMin,
            TargetFormat::Yaml,
            TargetFormat::Toml,
            TargetFormat::Jsonl,
            TargetFormat::Csv,
            TargetFormat::Tsv,
        ],
        SourceFormat::Csv | SourceFormat::Tsv => vec![
            TargetFormat::JsonPretty,
            TargetFormat::Jsonl,
            TargetFormat::Yaml,
            TargetFormat::Csv,
            TargetFormat::Tsv,
        ],
    }
}

pub fn parse_to_json(content: &str, src: SourceFormat) -> Result<serde_json::Value, String> {
    if content.len() > MAX_TRANSFORM_BYTES {
        return Err(format!(
            "source larger than {MAX_TRANSFORM_BYTES} byte transform limit"
        ));
    }
    match src {
        SourceFormat::Json => serde_json::from_str(content).map_err(|e| format!("JSON: {e}")),
        SourceFormat::Jsonl => {
            let mut rows = Vec::new();
            for (i, line) in content.lines().enumerate() {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let v: serde_json::Value =
                    serde_json::from_str(t).map_err(|e| format!("JSONL line {}: {e}", i + 1))?;
                rows.push(v);
            }
            Ok(serde_json::Value::Array(rows))
        }
        SourceFormat::Yaml => {
            let y: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(content).map_err(|e| format!("YAML: {e}"))?;
            yaml_to_json(&y)
        }
        SourceFormat::Toml => {
            let t: toml::Value = toml::from_str(content).map_err(|e| format!("TOML: {e}"))?;
            Ok(toml_to_json(&t))
        }
        SourceFormat::Csv | SourceFormat::Tsv => {
            let data = CsvData::parse(content, src == SourceFormat::Tsv, true);
            Ok(csv_to_json(&data))
        }
    }
}

fn yaml_to_json(v: &serde_yaml_ng::Value) -> Result<serde_json::Value, String> {
    Ok(match v {
        serde_yaml_ng::Value::Null => serde_json::Value::Null,
        serde_yaml_ng::Value::Bool(b) => serde_json::Value::Bool(*b),
        serde_yaml_ng::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                serde_json::Value::Number(i.into())
            } else if let Some(u) = n.as_u64() {
                serde_json::Value::Number(u.into())
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f)
                    .map(serde_json::Value::Number)
                    .unwrap_or(serde_json::Value::Null)
            } else {
                serde_json::Value::String(n.to_string())
            }
        }
        serde_yaml_ng::Value::String(s) => serde_json::Value::String(s.clone()),
        serde_yaml_ng::Value::Sequence(seq) => {
            let mut out = Vec::new();
            for item in seq {
                out.push(yaml_to_json(item)?);
            }
            serde_json::Value::Array(out)
        }
        serde_yaml_ng::Value::Mapping(map) => {
            let mut obj = serde_json::Map::new();
            for (k, val) in map {
                let key = match k {
                    serde_yaml_ng::Value::String(s) => s.clone(),
                    other => format!("{other:?}"),
                };
                obj.insert(key, yaml_to_json(val)?);
            }
            serde_json::Value::Object(obj)
        }
        serde_yaml_ng::Value::Tagged(t) => yaml_to_json(&t.value)?,
    })
}

fn toml_to_json(v: &toml::Value) -> serde_json::Value {
    match v {
        toml::Value::String(s) => serde_json::Value::String(s.clone()),
        toml::Value::Integer(i) => serde_json::Value::Number((*i).into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        toml::Value::Boolean(b) => serde_json::Value::Bool(*b),
        toml::Value::Datetime(dt) => serde_json::Value::String(dt.to_string()),
        toml::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(toml_to_json).collect())
        }
        toml::Value::Table(map) => {
            let mut obj = serde_json::Map::new();
            for (k, val) in map {
                obj.insert(k.clone(), toml_to_json(val));
            }
            serde_json::Value::Object(obj)
        }
    }
}

fn csv_to_json(data: &CsvData) -> serde_json::Value {
    let headers = data.headers();
    let mut rows = Vec::new();
    for row in data.data_rows() {
        let mut obj = serde_json::Map::new();
        for (i, cell) in row.iter().enumerate() {
            let key = headers
                .get(i)
                .cloned()
                .unwrap_or_else(|| format!("col_{}", i + 1));
            obj.insert(key, serde_json::Value::String(cell.clone()));
        }
        rows.push(serde_json::Value::Object(obj));
    }
    serde_json::Value::Array(rows)
}

fn json_to_csv(value: &serde_json::Value, delim: u8) -> Result<String, String> {
    let rows = match value {
        serde_json::Value::Array(items) => items,
        serde_json::Value::Object(_) => {
            return json_to_csv(&serde_json::Value::Array(vec![value.clone()]), delim);
        }
        _ => return Err("CSV export needs a JSON array of objects or a single object".into()),
    };
    let mut headers: Vec<String> = Vec::new();
    for item in rows {
        if let serde_json::Value::Object(map) = item {
            for k in map.keys() {
                if !headers.iter().any(|h| h == k) {
                    headers.push(k.clone());
                }
            }
        } else {
            return Err("CSV export needs objects in the array".into());
        }
    }
    let mut out = String::new();
    out.push_str(&format_csv_row(&headers, delim));
    out.push('\n');
    for item in rows {
        let map = item.as_object().unwrap();
        let cells: Vec<String> = headers
            .iter()
            .map(|h| match map.get(h) {
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(serde_json::Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            })
            .collect();
        out.push_str(&format_csv_row(&cells, delim));
        out.push('\n');
    }
    Ok(out)
}

fn json_to_toml(value: &serde_json::Value) -> Result<String, String> {
    let tv = json_to_toml_value(value)?;
    toml::to_string_pretty(&tv).map_err(|e| format!("TOML serialize: {e}"))
}

fn json_to_toml_value(value: &serde_json::Value) -> Result<toml::Value, String> {
    Ok(match value {
        serde_json::Value::Null => {
            return Err("TOML cannot represent null; convert to YAML/JSON instead".into());
        }
        serde_json::Value::Bool(b) => toml::Value::Boolean(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                toml::Value::Integer(i)
            } else if let Some(f) = n.as_f64() {
                toml::Value::Float(f)
            } else {
                toml::Value::String(n.to_string())
            }
        }
        serde_json::Value::String(s) => toml::Value::String(s.clone()),
        serde_json::Value::Array(items) => {
            let mut arr = Vec::new();
            for item in items {
                arr.push(json_to_toml_value(item)?);
            }
            toml::Value::Array(arr)
        }
        serde_json::Value::Object(map) => {
            let mut table = toml::map::Map::new();
            for (k, v) in map {
                table.insert(k.clone(), json_to_toml_value(v)?);
            }
            toml::Value::Table(table)
        }
    })
}

fn json_to_yaml(value: &serde_json::Value) -> Result<String, String> {
    serde_yaml_ng::to_string(value).map_err(|e| format!("YAML serialize: {e}"))
}

pub fn convert(content: &str, src: SourceFormat, target: TargetFormat) -> Result<String, String> {
    let value = parse_to_json(content, src)?;
    let out = match target {
        TargetFormat::JsonPretty => {
            serde_json::to_string_pretty(&value).map_err(|e| format!("JSON: {e}"))?
        }
        TargetFormat::JsonMin => serde_json::to_string(&value).map_err(|e| format!("JSON: {e}"))?,
        TargetFormat::Yaml => json_to_yaml(&value)?,
        TargetFormat::Toml => json_to_toml(&value)?,
        TargetFormat::Csv => json_to_csv(&value, b',')?,
        TargetFormat::Tsv => json_to_csv(&value, b'\t')?,
        TargetFormat::Jsonl => match &value {
            serde_json::Value::Array(items) => {
                let mut s = String::new();
                for item in items {
                    s.push_str(&serde_json::to_string(item).map_err(|e| format!("JSONL: {e}"))?);
                    s.push('\n');
                }
                s
            }
            other => {
                let mut s = serde_json::to_string(other).map_err(|e| format!("JSONL: {e}"))?;
                s.push('\n');
                s
            }
        },
    };
    if out.len() > MAX_TRANSFORM_PREVIEW_BYTES {
        let mut clipped = out;
        clipped.truncate(MAX_TRANSFORM_PREVIEW_BYTES);
        clipped.push_str("\n… truncated preview …\n");
        Ok(clipped)
    } else {
        Ok(out)
    }
}

pub fn default_save_name(source_title: &str, target: TargetFormat) -> String {
    let stem = source_title
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(source_title);
    format!("{stem}.converted.{}", target.extension())
}
