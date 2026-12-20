use std::io::{self, IsTerminal, Read, stdout};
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

    let format_override: Option<Format> = cli.format.map(Into::into);
    let theme_name: ThemeName = cli.theme.into();
    let stdin_is_tty = io::stdin().is_terminal();

    // Read piped stdin as raw bytes so both text AND piped images (`cat banner.png | peek`) work
    let piped_stdin: Option<Vec<u8>> = if cli.files.is_empty() && !stdin_is_tty {
        let mut buf = Vec::new();
        io::stdin()
            .read_to_end(&mut buf)
            .context("Failed to read from stdin")?;
        Some(buf)
    } else {
        None
    };

    if cli.files.is_empty() && piped_stdin.is_none() {
        let mut cmd = Cli::command();
        cmd.print_help()?;
        println!();
        return Ok(());
    }

    // Ensure terminal output goes to a real TTY (even when stdin is piped, crossterm's
    // `use-dev-tty` feature reads interactive keyboard/mouse events directly from `/dev/tty`).
    if !io::stdout().is_terminal() {
        bail!("peek requires an interactive terminal on stdout");
    }

    // Check if any file needs Kitty Graphics Protocol before querying stdio (keeps CSV/JSON/code instant)
    let mut needs_image_picker = false;
    if let Some(bytes) = &piped_stdin {
        if format_override == Some(Format::Image)
            || format_override == Some(Format::Markdown)
            || Format::is_image_bytes(bytes)
        {
            needs_image_picker = true;
        } else if format_override.is_none()
            && let Ok(s) = std::str::from_utf8(bytes)
            && Format::detect(None, s) == Format::Markdown
        {
            needs_image_picker = true;
        }
    } else {
        for path in &cli.files {
            if !path.exists() {
                bail!("File not found: {}", path.display());
            }
            if format_override == Some(Format::Image)
                || format_override == Some(Format::Markdown)
                || Format::is_image_path(path)
                || path.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "md" | "markdown" | "mdown" | "mkd" | "mdx"
                    )
                })
            {
                needs_image_picker = true;
            }
        }
    }

    let picker = if needs_image_picker && stdin_is_tty && io::stdout().is_terminal() {
        Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks())
    } else {
        Picker::halfblocks()
    };

    let cwd = std::env::current_dir().ok();
    let mut tabs: Vec<DocumentTab> = Vec::new();
    if let Some(bytes) = piped_stdin {
        let tab = DocumentTab::from_stdin_bytes(
            &bytes,
            format_override,
            cwd.as_deref(),
            picker,
            cli.full_width,
        )?;
        tabs.push(tab);
    } else {
        for path in &cli.files {
            let tab = DocumentTab::from_file(
                path.clone(),
                format_override,
                picker.clone(),
                cli.full_width,
            )
            .with_context(|| format!("Failed to open {}", path.display()))?;
            tabs.push(tab);
        }
    }

    run_tui(App::new(tabs, theme_name, !cli.no_watch))
}

fn run_tui(mut app: App) -> Result<()> {
    // Install panic hook that restores terminal cleanly before printing panic info
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, DisableMouseCapture);
        prev_hook(info);
    }));

    enable_raw_mode().context("Failed to enable terminal raw mode (is /dev/tty available?)")?;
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

    Ok(())
}

fn find_in_path(bin: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let candidate = dir.join(bin);
        candidate.is_file()
    })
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

    // Suspend TUI cleanly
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
    // Jump directly to current line for editors that support +<line>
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

    // Always restore TUI cleanly before returning
    let _ = enable_raw_mode();
    let _ = execute!(stdout(), EnterAlternateScreen, EnableMouseCapture);
    let _ = terminal.clear();

    match run_result {
        Ok(status) if status.success() => None,
        Ok(status) => Some(format!("Editor exited with status {status}")),
        Err(err) => Some(format!("Failed to launch {bin}: {err}")),
    }
}
