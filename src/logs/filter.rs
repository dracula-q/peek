//! Level filter for the log viewer.

use super::level::LogLevel;

/// Minimum-severity filter. `Unknown` stays visible so untagged lines are not lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelFilter {
    pub min: Option<LogLevel>,
}

impl Default for LevelFilter {
    fn default() -> Self {
        Self { min: None }
    }
}

impl LevelFilter {
    pub fn allows(self, level: LogLevel) -> bool {
        match self.min {
            None => true,
            Some(_) if level == LogLevel::Unknown => true,
            Some(min) => level >= min && level != LogLevel::Unknown,
        }
    }

    pub fn cycle_min(&mut self) {
        self.min = match self.min {
            None => Some(LogLevel::Debug),
            Some(LogLevel::Debug) | Some(LogLevel::Trace) => Some(LogLevel::Info),
            Some(LogLevel::Info) => Some(LogLevel::Warn),
            Some(LogLevel::Warn) => Some(LogLevel::Error),
            Some(LogLevel::Error) | Some(LogLevel::Fatal) | Some(LogLevel::Unknown) => None,
        };
    }

    pub fn clear(&mut self) {
        self.min = None;
    }

    pub fn label(self) -> &'static str {
        match self.min {
            None => "all",
            Some(level) => level.label(),
        }
    }
}
