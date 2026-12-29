//! Line normalisation: ANSI stripping, level detection, JSON extraction.

use super::level::LogLevel;

/// Result of inspecting one log line. `display` is ANSI-free and safe to paint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLine {
    pub raw: String,
    pub display: String,
    pub level: LogLevel,
    pub json: Option<String>,
}

/// Drop CSI / OSC / simple ESC sequences so TUI colours stay under our control.
pub fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    i += 1;
                    while i < bytes.len() {
                        let b = bytes[i];
                        i += 1;
                        if (0x40..=0x7e).contains(&b) {
                            break;
                        }
                    }
                }
                b']' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                b'(' | b')' => {
                    i += 1;
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                _ => {
                    i += 1;
                }
            }
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or('\u{fffd}');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Decode bytes as UTF-8 lossily and drop a trailing CR.
pub fn decode_line_bytes(bytes: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if text.ends_with('\r') {
        text.pop();
    }
    text
}

pub fn parse_log_line(raw: &str) -> ParsedLine {
    let display = strip_ansi(raw);
    let json = extract_json(&display).map(ToString::to_string);
    let level = detect_level(&display);
    ParsedLine {
        raw: raw.to_string(),
        display,
        level,
        json,
    }
}

/// Detect severity from JSON fields, syslog PRI, or bounded word tokens.
pub fn detect_level(line: &str) -> LogLevel {
    if let Some(json) = extract_json(line)
        && let Some(level) = level_from_json(json)
    {
        return level;
    }
    if let Some(level) = syslog_pri(line) {
        return level;
    }
    token_level(line).unwrap_or(LogLevel::Unknown)
}

fn syslog_pri(line: &str) -> Option<LogLevel> {
    let bytes = line.as_bytes();
    if bytes.first() != Some(&b'<') {
        return None;
    }
    let end = line.find('>')?;
    if end < 2 || end > 4 {
        return None;
    }
    let pri: u16 = line[1..end].parse().ok()?;
    Some(LogLevel::from_syslog_pri((pri % 8) as u8))
}

fn level_from_json(json: &str) -> Option<LogLevel> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let obj = value.as_object()?;
    for key in [
        "level",
        "severity",
        "lvl",
        "log_level",
        "loglevel",
        "Level",
        "SEVERITY",
    ] {
        if let Some(v) = obj.get(key) {
            if let Some(s) = v.as_str()
                && let Some(level) = LogLevel::parse_token(s)
            {
                return Some(level);
            }
            if let Some(n) = v.as_u64() {
                return Some(numeric_level(n));
            }
        }
    }
    None
}

fn numeric_level(n: u64) -> LogLevel {
    // Bunyan / some JSON loggers: 10 trace .. 60 fatal. Also accept syslog 0-7.
    match n {
        0..=7 => LogLevel::from_syslog_pri(n as u8),
        10 => LogLevel::Trace,
        20 => LogLevel::Debug,
        30 => LogLevel::Info,
        40 => LogLevel::Warn,
        50 => LogLevel::Error,
        60.. => LogLevel::Fatal,
        _ => LogLevel::Unknown,
    }
}

fn token_level(line: &str) -> Option<LogLevel> {
    let upper = line.to_ascii_uppercase();
    const TOKENS: &[(&str, LogLevel)] = &[
        ("FATAL", LogLevel::Fatal),
        ("CRITICAL", LogLevel::Fatal),
        ("PANIC", LogLevel::Fatal),
        ("ERROR", LogLevel::Error),
        ("WARNING", LogLevel::Warn),
        ("WARN", LogLevel::Warn),
        ("INFO", LogLevel::Info),
        ("DEBUG", LogLevel::Debug),
        ("TRACE", LogLevel::Trace),
    ];
    let mut best: Option<(usize, LogLevel)> = None;
    for (token, level) in TOKENS {
        if let Some(pos) = find_word(&upper, token) {
            match best {
                Some((prev, _)) if prev <= pos => {}
                _ => best = Some((pos, *level)),
            }
        }
    }
    best.map(|(_, level)| level)
}

fn find_word(hay: &str, word: &str) -> Option<usize> {
    let bytes = hay.as_bytes();
    let needle = word.as_bytes();
    if needle.is_empty() || hay.len() < word.len() {
        return None;
    }
    let mut start = 0;
    while let Some(rel) = hay[start..].find(word) {
        let pos = start + rel;
        let before_ok = pos == 0 || !is_word_byte(bytes[pos - 1]);
        let after = pos + needle.len();
        let after_ok = after >= bytes.len() || !is_word_byte(bytes[after]);
        if before_ok && after_ok {
            return Some(pos);
        }
        start = pos + 1;
        if start >= hay.len() {
            break;
        }
    }
    None
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Return the first JSON object or array embedded in `line`, if it parses.
pub fn extract_json(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    for (idx, b) in bytes.iter().enumerate() {
        if *b != b'{' && *b != b'[' {
            continue;
        }
        let slice = &line[idx..];
        if json_prefix_len(slice).is_some() {
            let len = json_prefix_len(slice)?;
            return Some(&slice[..len]);
        }
    }
    None
}

fn json_prefix_len(slice: &str) -> Option<usize> {
    let mut de = serde_json::Deserializer::from_str(slice).into_iter::<serde_json::Value>();
    match de.next() {
        Some(Ok(_)) => Some(de.byte_offset()),
        _ => None,
    }
}

/// Pretty-print JSON, refusing payloads larger than `max_bytes`.
pub fn pretty_json(slice: &str, max_bytes: usize) -> Option<String> {
    if slice.len() > max_bytes {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(slice).ok()?;
    serde_json::to_string_pretty(&value).ok()
}
