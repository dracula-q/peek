//! User configuration from `~/.config/peek/config.toml`.
//! Missing file means built-in defaults. Unknown keys are ignored.
//! A parse error yields a warning and defaults; peek still starts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::Deserialize;

use crate::limits::Limits;
use crate::theme::ThemeName;

#[derive(Debug, Clone)]
pub struct Config {
    pub theme: ThemeName,
    pub wrap: bool,
    pub watch: bool,
    pub keymap: Keymap,
    pub limits: Limits,
    pub warning: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeName::Kitty,
            wrap: false,
            watch: true,
            keymap: Keymap::default(),
            limits: Limits::default(),
            warning: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Keymap {
    pub palette: Chord,
    pub goto_line: Chord,
    pub close_tab: Chord,
    pub open_file: Chord,
    pub recent: Chord,
    pub restore_tab: Chord,
    pub quit: Chord,
    pub wrap: Chord,
    pub split: Chord,
    pub split_focus: Chord,
    pub bookmark_toggle: Chord,
    pub bookmark_next: Chord,
    pub bookmark_prev: Chord,
    pub history_back: Chord,
    pub history_forward: Chord,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            palette: Chord::parse("ctrl-p").unwrap(),
            goto_line: Chord::parse("ctrl-g").unwrap(),
            close_tab: Chord::parse("ctrl-w").unwrap(),
            open_file: Chord::parse("ctrl-o").unwrap(),
            recent: Chord::parse("ctrl-r").unwrap(),
            restore_tab: Chord::parse("ctrl-z").unwrap(),
            quit: Chord::parse("ctrl-c").unwrap(),
            wrap: Chord::parse("alt-z").unwrap(),
            split: Chord::parse("ctrl-\\").unwrap(),
            split_focus: Chord::parse("f6").unwrap(),
            bookmark_toggle: Chord::parse("ctrl-b").unwrap(),
            bookmark_next: Chord::parse("ctrl-n").unwrap(),
            bookmark_prev: Chord::parse("ctrl-shift-n").unwrap(),
            history_back: Chord::parse("alt-left").unwrap(),
            history_forward: Chord::parse("alt-right").unwrap(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl Chord {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().to_ascii_lowercase();
        if raw.is_empty() {
            return None;
        }
        let mut modifiers = KeyModifiers::NONE;
        let mut key_part = raw.as_str();
        loop {
            if let Some(rest) = key_part.strip_prefix("ctrl-") {
                modifiers |= KeyModifiers::CONTROL;
                key_part = rest;
            } else if let Some(rest) = key_part.strip_prefix("alt-") {
                modifiers |= KeyModifiers::ALT;
                key_part = rest;
            } else if let Some(rest) = key_part.strip_prefix("shift-") {
                modifiers |= KeyModifiers::SHIFT;
                key_part = rest;
            } else {
                break;
            }
        }
        let code = match key_part {
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "enter" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "backspace" => KeyCode::Backspace,
            "\\" => KeyCode::Char('\\'),
            s if s.len() == 1 => KeyCode::Char(s.chars().next()?),
            s if s.starts_with('f') => {
                let n: u8 = s[1..].parse().ok()?;
                if (1..=12).contains(&n) {
                    KeyCode::F(n)
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        Some(Self { code, modifiers })
    }

    pub fn matches(self, key: KeyEvent) -> bool {
        if self.code != key.code {
            // Shift-n often arrives as Char('N') without SHIFT depending on terminal.
            if let (KeyCode::Char(want), KeyCode::Char(got)) = (self.code, key.code) {
                if want.eq_ignore_ascii_case(&got)
                    && self.modifiers.contains(KeyModifiers::SHIFT)
                    && key.modifiers.contains(KeyModifiers::CONTROL)
                    && self.modifiers.contains(KeyModifiers::CONTROL)
                {
                    return true;
                }
            }
            return false;
        }
        let needed = self.modifiers;
        let got = key.modifiers;
        if needed.contains(KeyModifiers::CONTROL) != got.contains(KeyModifiers::CONTROL) {
            return false;
        }
        if needed.contains(KeyModifiers::ALT) != got.contains(KeyModifiers::ALT) {
            return false;
        }
        if needed.contains(KeyModifiers::SHIFT) && !got.contains(KeyModifiers::SHIFT) {
            // Accept uppercase letter as Shift.
            if let KeyCode::Char(c) = key.code
                && c.is_ascii_uppercase()
            {
                return true;
            }
            return false;
        }
        true
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ConfigFile {
    theme: Option<String>,
    wrap: Option<bool>,
    watch: Option<bool>,
    keymap: HashMap<String, String>,
    limits: LimitsFile,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct LimitsFile {
    snapshot_bytes: Option<usize>,
    large_file_bytes: Option<u64>,
    max_decompressed_bytes: Option<u64>,
    max_archive_entries: Option<usize>,
    log_ring_lines: Option<usize>,
    window_bytes: Option<usize>,
    clipboard_bytes: Option<usize>,
}

pub fn config_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("peek");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join("peek");
    }
    PathBuf::from(".config").join("peek")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn load() -> Config {
    load_from(&config_path())
}

pub fn load_from(path: &Path) -> Config {
    let mut cfg = Config::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return cfg;
    };
    match parse_config(&text) {
        Ok(parsed) => parsed,
        Err(err) => {
            cfg.warning = Some(format!("config.toml: {err}; using defaults"));
            cfg
        }
    }
}

pub fn parse_config(text: &str) -> Result<Config, String> {
    let file: ConfigFile = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut cfg = Config::default();
    if let Some(theme) = file.theme.as_deref() {
        cfg.theme = ThemeName::parse(theme).unwrap_or(ThemeName::Kitty);
    }
    if let Some(wrap) = file.wrap {
        cfg.wrap = wrap;
    }
    if let Some(watch) = file.watch {
        cfg.watch = watch;
    }
    apply_keymap(&mut cfg.keymap, &file.keymap);
    if let Some(v) = file.limits.snapshot_bytes {
        cfg.limits.snapshot_bytes = v;
    }
    if let Some(v) = file.limits.large_file_bytes {
        cfg.limits.large_file_bytes = v;
    }
    if let Some(v) = file.limits.max_decompressed_bytes {
        cfg.limits.max_decompressed_bytes = v;
    }
    if let Some(v) = file.limits.max_archive_entries {
        cfg.limits.max_archive_entries = v;
    }
    if let Some(v) = file.limits.log_ring_lines {
        cfg.limits.log_ring_lines = v;
    }
    if let Some(v) = file.limits.window_bytes {
        cfg.limits.window_bytes = v;
    }
    if let Some(v) = file.limits.clipboard_bytes {
        cfg.limits.clipboard_bytes = v;
    }
    cfg.limits = cfg.limits.clamp();
    Ok(cfg)
}

fn apply_keymap(map: &mut Keymap, raw: &HashMap<String, String>) {
    let set = |slot: &mut Chord, key: &str| {
        if let Some(val) = raw.get(key)
            && let Some(ch) = Chord::parse(val)
        {
            *slot = ch;
        }
    };
    set(&mut map.palette, "palette");
    set(&mut map.goto_line, "goto_line");
    set(&mut map.close_tab, "close_tab");
    set(&mut map.open_file, "open_file");
    set(&mut map.recent, "recent");
    set(&mut map.restore_tab, "restore_tab");
    set(&mut map.quit, "quit");
    set(&mut map.wrap, "wrap");
    set(&mut map.split, "split");
    set(&mut map.split_focus, "split_focus");
    set(&mut map.bookmark_toggle, "bookmark_toggle");
    set(&mut map.bookmark_next, "bookmark_next");
    set(&mut map.bookmark_prev, "bookmark_prev");
    set(&mut map.history_back, "history_back");
    set(&mut map.history_forward, "history_forward");
}
