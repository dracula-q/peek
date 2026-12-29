use std::path::PathBuf;

use clap::{CommandFactory, Parser, ValueEnum};
use clap_complete::{Shell, generate};

use crate::format::Format;
use crate::theme::ThemeName;

#[derive(Debug, Parser)]
#[command(
    name = "peek",
    version,
    about = "Fast native terminal file viewer for local files and stdin",
    long_about = "PEEK — Fast native Rust TUI file viewer for local files and stdin on Linux.\n\nWorks in most Linux terminals with a TTY. Fish, Kitty and Arch Linux are optional.\nSupports Markdown, CSV/TSV, JSON/JSONL/YAML/TOML, images, archives, documents, diffs and logs."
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

    /// Compare two local files (`peek --diff OLD NEW`)
    #[arg(long = "diff", num_args = 2, value_names = ["OLD", "NEW"])]
    pub diff: Option<Vec<PathBuf>>,

    /// Show uncommitted git changes in the current repository
    #[arg(long = "git")]
    pub git: bool,

    /// Show git blame for FILE
    #[arg(long = "blame", value_name = "FILE")]
    pub blame: Option<PathBuf>,

    /// Show git history for FILE
    #[arg(long = "history", value_name = "FILE")]
    pub history: Option<PathBuf>,

    /// Revision used with `--history FILE --commit REV`
    #[arg(long = "commit", value_name = "REV")]
    pub commit: Option<String>,

    /// Follow a growing local file without loading it entirely
    #[arg(long = "follow", value_name = "FILE")]
    pub follow: Option<PathBuf>,

    /// Open the local clipboard as a snapshot (image / JSON / Markdown / code / text)
    #[arg(long = "clipboard")]
    pub clipboard: bool,

    /// Treat stdin or FILE as a log stream
    #[arg(long = "log")]
    pub log: bool,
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
    Dir,
    Pdf,
    Docx,
    Xlsx,
    Ods,
    Ipynb,
    #[value(alias = "zip")]
    Archive,
    Sqlite,
    Svg,
    Audio,
    Video,
    #[value(alias = "bin")]
    Hex,
    Env,
    Diff,
    Log,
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
            FormatArg::Dir => Format::Directory,
            FormatArg::Pdf => Format::Pdf,
            FormatArg::Docx => Format::Docx,
            FormatArg::Xlsx => Format::Xlsx,
            FormatArg::Ods => Format::Ods,
            FormatArg::Ipynb => Format::Ipynb,
            FormatArg::Archive => Format::Archive,
            FormatArg::Sqlite => Format::Sqlite,
            FormatArg::Svg => Format::Svg,
            FormatArg::Audio => Format::Audio,
            FormatArg::Video => Format::Video,
            FormatArg::Hex => Format::Hex,
            FormatArg::Env => Format::Env,
            FormatArg::Diff => Format::Diff,
            FormatArg::Log => Format::Log,
        }
    }
}

impl Cli {
    /// True when `-t` / `--theme` was present on the command line.
    pub fn theme_explicit() -> bool {
        std::env::args().any(|a| a == "-t" || a == "--theme" || a.starts_with("--theme="))
    }

    pub fn wants_special_mode(&self) -> bool {
        self.diff.is_some()
            || self.git
            || self.blame.is_some()
            || self.history.is_some()
            || self.follow.is_some()
            || self.clipboard
            || self.log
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
