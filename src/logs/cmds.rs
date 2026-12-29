//! Palette commands exported to the host.

use crate::commands::CommandSpec;

pub fn commands() -> &'static [CommandSpec] {
    &[
        CommandSpec {
            id: "logs.follow",
            title: "Logs: pause / resume follow",
            keys: "Space",
        },
        CommandSpec {
            id: "logs.filter",
            title: "Logs: cycle level filter",
            keys: "F",
        },
        CommandSpec {
            id: "logs.fold",
            title: "Logs: fold repeated lines",
            keys: "z",
        },
        CommandSpec {
            id: "logs.json",
            title: "Logs: pretty JSON of current line",
            keys: "J",
        },
        CommandSpec {
            id: "logs.search",
            title: "Logs: search",
            keys: "/",
        },
        CommandSpec {
            id: "logs.browse",
            title: "Logs: browse whole file",
            keys: "b",
        },
        CommandSpec {
            id: "logs.copy",
            title: "Logs: copy current line",
            keys: "y",
        },
    ]
}
