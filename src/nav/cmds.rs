//! Palette command descriptors owned by nav. `mod.rs` maps them to the host
//! `CommandSpec` once `crate::commands` is exported.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavCommand {
    pub id: &'static str,
    pub title: &'static str,
    pub keys: &'static str,
}

pub fn nav_commands() -> &'static [NavCommand] {
    &[
        NavCommand {
            id: "nav.tree",
            title: "Open file tree",
            keys: "peek .",
        },
        NavCommand {
            id: "nav.sidebar",
            title: "Toggle file sidebar",
            keys: "Ctrl-b is bookmark; sidebar via palette",
        },
        NavCommand {
            id: "nav.fuzzy",
            title: "Fuzzy find file",
            keys: "/",
        },
        NavCommand {
            id: "nav.search",
            title: "Search project",
            keys: "f",
        },
        NavCommand {
            id: "nav.outline",
            title: "Code outline",
            keys: "o",
        },
        NavCommand {
            id: "nav.preview",
            title: "Toggle instant preview",
            keys: "p",
        },
        NavCommand {
            id: "nav.git_refresh",
            title: "Refresh git status",
            keys: "g",
        },
        NavCommand {
            id: "nav.hidden",
            title: "Toggle hidden files",
            keys: "H",
        },
        NavCommand {
            id: "nav.ignored",
            title: "Toggle ignored files",
            keys: "i",
        },
    ]
}
