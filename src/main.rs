use std::io::{self, IsTerminal, stdout};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser};
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui_image::picker::Picker;

use peek::app::{App, ExternalEditRequest};
use peek::cli::{Cli, generate_completions};
use peek::format::Format;
use peek::host::{self, ClipboardPayload, StdinDecision};
use peek::theme::ThemeName;
use peek::viewers::DocumentTab;

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, DisableMouseCapture);
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Some(shell) = cli.completions {
        print!("{}", generate_completions(shell));
        return Ok(());
    }

    let mut config = peek::config::load();
    let format_override: Option<Format> = cli.format.map(Into::into);
    let theme_name: ThemeName = if Cli::theme_explicit() {
        cli.theme.into()
    } else {
        config.theme
    };
    if cli.no_watch {
        config.watch = false;
    }
    let stdin_is_tty = io::stdin().is_terminal();

    if cli.files.is_empty() && stdin_is_tty && !cli.wants_special_mode() {
        let mut cmd = Cli::command();
        cmd.print_help()?;
        println!();
        return Ok(());
    }

    if !io::stdout().is_terminal() {
        bail!("peek requires an interactive terminal on stdout");
    }

    if !stdin_is_tty {
        host::prepare_piped_stdio().map_err(|e| anyhow::anyhow!(e))?;
    }

    let mut needs_image_picker = false;
    if cli.clipboard {
        needs_image_picker = true;
    }
    for path in &cli.files {
        if !path.exists() {
            bail!("File not found: {}", path.display());
        }
        if format_override == Some(Format::Image)
            || format_override == Some(Format::Markdown)
            || format_override == Some(Format::Svg)
            || format_override == Some(Format::Video)
            || format_override == Some(Format::Pdf)
            || Format::is_image_path(path)
            || peek::media::is_extended_media_path(path)
            || path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "md" | "markdown" | "mdown" | "mkd" | "mdx" | "pdf" | "svg"
                    )
                })
        {
            needs_image_picker = true;
        }
    }

    let picker = if needs_image_picker && stdin_is_tty && io::stdout().is_terminal() {
        Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks())
    } else {
        Picker::halfblocks()
    };

    let cwd = std::env::current_dir().ok();
    let mut tabs: Vec<DocumentTab> = Vec::new();

    if let Some(paths) = &cli.diff {
        if paths.len() != 2 {
            bail!("--diff requires OLD and NEW");
        }
        tabs.push(DocumentTab::from_diff(
            paths[0].clone(),
            paths[1].clone(),
            &config.limits,
        ));
    } else if cli.git {
        let cwd = cwd.clone().unwrap_or_else(|| PathBuf::from("."));
        tabs.push(DocumentTab::from_git(cwd));
    } else if let Some(path) = &cli.blame {
        if !path.exists() {
            bail!("File not found: {}", path.display());
        }
        tabs.push(DocumentTab::from_blame(path.clone()));
    } else if let Some(path) = &cli.history {
        if !path.exists() {
            bail!("File not found: {}", path.display());
        }
        tabs.push(DocumentTab::from_history(path.clone(), cli.commit.clone()));
    } else if let Some(path) = &cli.follow {
        if !path.exists() {
            bail!("File not found: {}", path.display());
        }
        tabs.push(DocumentTab::from_follow_file(path.clone(), &config.limits));
    } else if cli.log && cli.files.is_empty() && !stdin_is_tty {
        match host::decide_piped_stdin(&config.limits).map_err(|e| anyhow::anyhow!(e))? {
            StdinDecision::Snapshot(bytes) => {
                tabs.push(DocumentTab::from_log_bytes(
                    "<stdin>",
                    &bytes,
                    &config.limits,
                ));
            }
            StdinDecision::Follow(pump) => {
                tabs.push(DocumentTab::from_stdin_follow(pump, &config.limits));
            }
        }
    } else if cli.clipboard {
        match host::read_clipboard(&config.limits) {
            Ok(ClipboardPayload::Image { bytes, .. }) => {
                tabs.push(DocumentTab::from_stdin_bytes(
                    &bytes,
                    Some(Format::Image),
                    cwd.as_deref(),
                    picker.clone(),
                    cli.full_width,
                )?);
                if let Some(tab) = tabs.last_mut() {
                    tab.title = "<clipboard>".into();
                }
            }
            Ok(ClipboardPayload::Text(text)) => {
                let kind = host::classify_clipboard_text(&text);
                let fmt = match kind {
                    host::ClipboardKind::Json => Some(Format::Json),
                    host::ClipboardKind::Markdown => Some(Format::Markdown),
                    host::ClipboardKind::Code | host::ClipboardKind::Text => None,
                    host::ClipboardKind::Image => Some(Format::Image),
                };
                let mut tab = DocumentTab::from_memory(
                    "<clipboard>".into(),
                    &text,
                    fmt,
                    cwd.as_deref(),
                    picker.clone(),
                    cli.full_width,
                );
                tab.title = "<clipboard>".into();
                tabs.push(tab);
            }
            Err(err) => bail!("{err}"),
        }
    } else if cli.files.is_empty() && !stdin_is_tty {
        match host::decide_piped_stdin(&config.limits).map_err(|e| anyhow::anyhow!(e))? {
            StdinDecision::Snapshot(bytes) => {
                if format_override == Some(Format::Image)
                    || format_override == Some(Format::Markdown)
                    || Format::is_image_bytes(&bytes)
                {
                    // picker already chosen conservatively below if needed
                }
                let tab = DocumentTab::from_stdin_bytes(
                    &bytes,
                    format_override,
                    cwd.as_deref(),
                    picker.clone(),
                    cli.full_width,
                )?;
                tabs.push(tab);
            }
            StdinDecision::Follow(pump) => {
                tabs.push(DocumentTab::from_stdin_follow(pump, &config.limits));
            }
        }
    } else {
        for path in &cli.files {
            if cli.log && path.is_file() {
                tabs.push(DocumentTab::from_log_file(path.clone(), &config.limits));
                continue;
            }
            let tab = DocumentTab::from_file_with_limits(
                path.clone(),
                format_override,
                picker.clone(),
                cli.full_width,
                &config.limits,
            )
            .with_context(|| format!("Failed to open {}", path.display()))?;
            tabs.push(tab);
        }
    }

    if tabs.is_empty() {
        bail!("nothing to open");
    }

    let watch = config.watch && !cli.no_watch;
    let mut app = App::new(tabs, theme_name, watch);
    app.configure(&config, picker, cli.full_width, true);
    let role_cmds: Vec<_> = host::role_command_slices()
        .into_iter()
        .flatten()
        .copied()
        .collect();
    app.set_extra_commands(role_cmds);
    run_tui(app)
}

fn run_tui(mut app: App) -> Result<()> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, DisableMouseCapture);
        prev_hook(info);
    }));

    enable_raw_mode()
        .context("Failed to enable terminal raw mode (need a TTY on stdin or stdout)")?;
    execute!(stdout(), EnterAlternateScreen, EnableMouseCapture)
        .context("Failed to enter alternate screen")?;
    let _guard = TerminalGuard;

    let backend = CrosstermBackend::new(stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    loop {
        terminal.draw(|frame| app.render(frame))?;

        if app.should_quit {
            break;
        }

        if let Some(req) = app.pending_external_edit.take() {
            let err = launch_external_editor(&req, &mut terminal);
            app.finish_external_edit(req.tab_idx, err);
            continue;
        }

        if event::poll(Duration::from_millis(50))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    app.handle_key(key);
                }
                Event::Mouse(mouse) => {
                    app.handle_mouse(mouse);
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        }

        app.tick();
    }

    app.persist_if_needed();
    Ok(())
}

fn find_in_path(bin: &str) -> bool {
    host::which(bin).is_some()
}

fn resolve_editor() -> Option<String> {
    for var in ["VISUAL", "EDITOR"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    for candidate in ["nvim", "vim", "nano", "vi"] {
        if find_in_path(candidate) {
            return Some(candidate.to_string());
        }
    }
    None
}

fn launch_external_editor(
    req: &ExternalEditRequest,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) -> Option<String> {
    let Some(editor_cmd) = resolve_editor() else {
        return Some("No $VISUAL/$EDITOR found (use Ctrl-e for inline editor)".to_string());
    };

    let _ = disable_raw_mode();
    let _ = execute!(stdout(), LeaveAlternateScreen, DisableMouseCapture);

    let mut parts = editor_cmd.split_whitespace();
    let bin = parts.next().unwrap_or("nvim");
    let extra_args: Vec<&str> = parts.collect();
    let base_name = PathBuf::from(bin)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bin)
        .to_ascii_lowercase();

    let mut cmd = Command::new(bin);
    cmd.args(extra_args);
    if req.line > 1
        && matches!(
            base_name.as_str(),
            "nvim" | "vim" | "vi" | "nano" | "hx" | "helix" | "micro" | "emacs" | "kak"
        )
    {
        cmd.arg(format!("+{}", req.line));
    }
    cmd.arg(&req.path);

    let run_result = cmd.status();

    let _ = enable_raw_mode();
    let _ = execute!(stdout(), EnterAlternateScreen, EnableMouseCapture);
    let _ = terminal.clear();

    match run_result {
        Ok(status) if status.success() => None,
        Ok(status) => Some(format!("Editor exited with status {status}")),
        Err(err) => Some(format!("Failed to launch {bin}: {err}")),
    }
}
