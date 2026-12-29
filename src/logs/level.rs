//! Log severity detection for plain text and JSON lines.

/// Severity used for colouring, filters and counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
    Unknown,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Trace => "TRACE",
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
            LogLevel::Fatal => "FATAL",
            LogLevel::Unknown => "UNK",
        }
    }

    pub fn is_error(self) -> bool {
        matches!(self, LogLevel::Error | LogLevel::Fatal)
    }

    pub fn is_warn(self) -> bool {
        matches!(self, LogLevel::Warn)
    }

    /// Parse a level token from JSON or a bare word.
    pub fn parse_token(raw: &str) -> Option<Self> {
        let t = raw
            .trim()
            .trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if t.is_empty() {
            return None;
        }
        Some(match t.to_ascii_uppercase().as_str() {
            "TRACE" | "TRC" => LogLevel::Trace,
            "DEBUG" | "DBG" | "D" => LogLevel::Debug,
            "INFO" | "INFORMATION" | "NOTICE" | "I" => LogLevel::Info,
            "WARN" | "WARNING" | "W" => LogLevel::Warn,
            "ERROR" | "ERR" | "E" => LogLevel::Error,
            "FATAL" | "CRITICAL" | "CRIT" | "ALERT" | "EMERG" | "PANIC" => LogLevel::Fatal,
            _ => return None,
        })
    }

    /// Syslog PRI values 0..=7 mapped onto the local scale.
    pub fn from_syslog_pri(pri: u8) -> Self {
        match pri {
            0 | 1 | 2 => LogLevel::Fatal,
            3 => LogLevel::Error,
            4 => LogLevel::Warn,
            5 | 6 => LogLevel::Info,
            7 => LogLevel::Debug,
            _ => LogLevel::Unknown,
        }
    }
}
