//! Command palette entries. Core registers global commands; each role exports
//! `commands()` and the integrator concatenates them. Missing roles simply
//! contribute nothing, so startup stays intact.

/// Static description of a palette command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub keys: &'static str,
}

/// Global commands implemented by the core shell.
pub fn commands() -> &'static [CommandSpec] {
    &[
        CommandSpec {
            id: "core.palette",
            title: "Command palette",
            keys: "Ctrl-p",
        },
        CommandSpec {
            id: "core.goto_line",
            title: "Go to line",
            keys: "Ctrl-g",
        },
        CommandSpec {
            id: "core.close_tab",
            title: "Close tab",
            keys: "Ctrl-w",
        },
        CommandSpec {
            id: "core.open_file",
            title: "Open file",
            keys: "Ctrl-o",
        },
        CommandSpec {
            id: "core.recent",
            title: "Recent files",
            keys: "Ctrl-r",
        },
        CommandSpec {
            id: "core.restore_tab",
            title: "Restore closed tab",
            keys: "Ctrl-z",
        },
        CommandSpec {
            id: "core.quit",
            title: "Quit",
            keys: "q / Ctrl-c",
        },
        CommandSpec {
            id: "core.help",
            title: "Help",
            keys: "?",
        },
        CommandSpec {
            id: "core.theme",
            title: "Cycle theme",
            keys: "T",
        },
        CommandSpec {
            id: "core.watch",
            title: "Toggle live reload",
            keys: "w",
        },
        CommandSpec {
            id: "core.wrap",
            title: "Toggle word wrap",
            keys: "Alt-z",
        },
        CommandSpec {
            id: "core.split",
            title: "Toggle split view",
            keys: "Ctrl-\\",
        },
        CommandSpec {
            id: "core.split_focus",
            title: "Focus other split pane",
            keys: "F6",
        },
        CommandSpec {
            id: "core.bookmark_toggle",
            title: "Toggle bookmark",
            keys: "Ctrl-b",
        },
        CommandSpec {
            id: "core.bookmark_next",
            title: "Next bookmark",
            keys: "Ctrl-n",
        },
        CommandSpec {
            id: "core.bookmark_prev",
            title: "Previous bookmark",
            keys: "Ctrl-Shift-n",
        },
        CommandSpec {
            id: "core.sidebar",
            title: "Toggle sidebar slot",
            keys: "Ctrl-e is editor; sidebar: palette",
        },
        CommandSpec {
            id: "core.copy_selection",
            title: "Copy mouse selection",
            keys: "y",
        },
        CommandSpec {
            id: "core.history_back",
            title: "History back",
            keys: "Alt-Left",
        },
        CommandSpec {
            id: "core.history_forward",
            title: "History forward",
            keys: "Alt-Right",
        },
        CommandSpec {
            id: "core.edit_inline",
            title: "Inline editor",
            keys: "Ctrl-e",
        },
        CommandSpec {
            id: "core.edit_external",
            title: "Open in $EDITOR",
            keys: "e",
        },
    ]
}

/// Case-insensitive fuzzy subsequence match. Empty query matches everything.
pub fn fuzzy_match(query: &str, candidate: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let c = candidate.to_lowercase();
    if c.contains(&q) {
        return true;
    }
    let mut it = c.chars();
    for qc in q.chars() {
        loop {
            match it.next() {
                Some(cc) if cc == qc => break,
                Some(_) => continue,
                None => return false,
            }
        }
    }
    true
}

/// Filter commands by title, id or keys.
pub fn filter_commands<'a>(specs: &'a [CommandSpec], query: &str) -> Vec<&'a CommandSpec> {
    specs
        .iter()
        .filter(|c| {
            fuzzy_match(query, c.title) || fuzzy_match(query, c.id) || fuzzy_match(query, c.keys)
        })
        .collect()
}

/// Collect core commands plus optional role slices supplied by the integrator.
pub fn all_commands(role_slices: &[&'static [CommandSpec]]) -> Vec<CommandSpec> {
    let mut out: Vec<CommandSpec> = commands().to_vec();
    for slice in role_slices {
        out.extend_from_slice(slice);
    }
    out
}
