//! Parse `.env` files and mask secret values.

use super::limits::MAX_ENV_BYTES;

#[derive(Debug, Clone)]
pub struct EnvEntry {
    pub line_no: usize,
    pub raw: String,
    pub key: Option<String>,
    pub value: Option<String>,
    pub comment: bool,
    pub secret: bool,
}

pub fn parse_env(content: &str) -> Result<Vec<EnvEntry>, String> {
    if content.len() > MAX_ENV_BYTES {
        return Err(format!(".env larger than {MAX_ENV_BYTES} byte limit"));
    }
    let mut out = Vec::new();
    for (i, line) in content.lines().enumerate() {
        let raw = line.to_string();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out.push(EnvEntry {
                line_no: i + 1,
                raw,
                key: None,
                value: None,
                comment: true,
                secret: false,
            });
            continue;
        }
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        if let Some((k, v)) = body.split_once('=') {
            let key = k.trim().to_string();
            let value = unquote(v.trim());
            let secret = is_secret_key(&key) || looks_like_secret_value(&value);
            out.push(EnvEntry {
                line_no: i + 1,
                raw,
                key: Some(key),
                value: Some(value),
                comment: false,
                secret,
            });
        } else {
            out.push(EnvEntry {
                line_no: i + 1,
                raw,
                key: None,
                value: None,
                comment: true,
                secret: false,
            });
        }
    }
    Ok(out)
}

fn unquote(v: &str) -> String {
    let t = v.trim();
    if t.len() >= 2 {
        let b = t.as_bytes();
        if (b[0] == b'"' && b[t.len() - 1] == b'"') || (b[0] == b'\'' && b[t.len() - 1] == b'\'') {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

pub fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_uppercase();
    const MARKERS: &[&str] = &[
        "SECRET",
        "TOKEN",
        "PASSWORD",
        "PASSWD",
        "PASS",
        "API_KEY",
        "APIKEY",
        "PRIVATE",
        "CREDENTIAL",
        "AUTH",
        "ACCESS_KEY",
        "SESSION",
        "COOKIE",
        "CERT",
        "PWD",
    ];
    MARKERS.iter().any(|m| k.contains(m))
}

fn looks_like_secret_value(value: &str) -> bool {
    let v = value.trim();
    if v.len() >= 24
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_' | '.'))
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars().any(|c| c.is_ascii_alphabetic())
    {
        return true;
    }
    false
}

pub fn mask_value(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let n = value.chars().count();
    if n <= 4 {
        return "****".into();
    }
    let prefix: String = value.chars().take(2).collect();
    format!("{prefix}{}****", "*".repeat(n.saturating_sub(6).min(12)))
}

pub fn display_value(entry: &EnvEntry, reveal: bool) -> String {
    match &entry.value {
        Some(v) if entry.secret && !reveal => mask_value(v),
        Some(v) => v.clone(),
        None => String::new(),
    }
}
