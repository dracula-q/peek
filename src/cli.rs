use std::path::PathBuf;

use clap::{CommandFactory, Parser, ValueEnum};
use clap_complete::{Shell, generate};

use crate::format::Format;
use crate::theme::ThemeName;

#[derive(Debug, Parser)]
#[command(
    name = "peek",
    version,
    about = "Fast native terminal file viewer for Kitty (Markdown, CSV/TSV, JSON/JSONL/YAML/TOML)",
    long_about = "PEEK — Fast native Rust TUI file viewer for Arch Linux + Kitty + Fish.\n\nSupports Markdown with inline Kitty Graphics images & ToC, virtualized CSV/TSV tables with sorting/filtering/statistics, and collapsible JSON/JSONL/YAML/TOML trees with JSONPath & deep search."
)]
pub struct Cli {
    /// One or more files to open in tabs. Reads from stdin when omitted and stdin is piped.
    #[arg(value_name = "FILE")]
    pub files: Vec<PathBuf>,

    /// Override automatic format detection
    #[arg(short = 'f', long = "format", value_enum)]
    pub format: Option<FormatArg>,

    /// Color theme
    #[arg(short = 't', long = "theme", value_enum, default_value_t = ThemeArg::Kitty)]
    pub theme: ThemeArg,

    /// Disable automatic live-reload file watching on startup
    #[arg(long = "no-watch")]
    pub no_watch: bool,

    /// Start Markdown viewer in full-width mode (no readable column cap)
    #[arg(long = "full-width")]
    pub full_width: bool,

    /// Generate shell completions (e.g. `peek --completions fish`) and exit
    #[arg(long = "completions", value_enum, value_name = "SHELL")]
    pub completions: Option<Shell>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FormatArg {
    #[value(alias = "markdown")]
    Md,
    Csv,
    Tsv,
    Json,
    #[value(alias = "ndjson")]
    Jsonl,
    #[value(alias = "yml")]
    Yaml,
    Toml,
    #[value(alias = "img")]
    Image,
    #[value(alias = "txt")]
    Text,
}

impl From<FormatArg> for Format {
    fn from(arg: FormatArg) -> Self {
        match arg {
            FormatArg::Md => Format::Markdown,
            FormatArg::Csv => Format::Csv,
            FormatArg::Tsv => Format::Tsv,
            FormatArg::Json => Format::Json,
            FormatArg::Jsonl => Format::Jsonl,
            FormatArg::Yaml => Format::Yaml,
            FormatArg::Toml => Format::Toml,
            FormatArg::Image => Format::Image,
            FormatArg::Text => Format::Text,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ThemeArg {
    Kitty,
    #[value(name = "catppuccin-mocha", alias = "catppuccin")]
    CatppuccinMocha,
    #[value(name = "tokyo-night", alias = "tokyo")]
    TokyoNight,
    Light,
}

impl From<ThemeArg> for ThemeName {
    fn from(arg: ThemeArg) -> Self {
        match arg {
            ThemeArg::Kitty => ThemeName::Kitty,
            ThemeArg::CatppuccinMocha => ThemeName::CatppuccinMocha,
            ThemeArg::TokyoNight => ThemeName::TokyoNight,
            ThemeArg::Light => ThemeName::Light,
        }
    }
}

/// Generate shell completion script for the given shell into a String.
pub fn generate_completions(shell: Shell) -> String {
    let mut cmd = Cli::command();
    let mut buf = Vec::new();
    generate(shell, &mut cmd, "peek", &mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}
