//! Test-only module root so `tests/role_nav.rs` can compile nav logic before
//! the integrator adds `pub mod nav` and host modules to `src/lib.rs`.
//! The library entry point remains `src/nav/mod.rs`.

#![allow(dead_code)]

#[path = "action.rs"]
pub mod action;
#[path = "cmds.rs"]
pub mod cmds;
#[path = "fuzzy.rs"]
pub mod fuzzy;
#[path = "gitignore.rs"]
pub mod gitignore;
#[path = "gitstatus.rs"]
pub mod gitstatus;
#[path = "limits.rs"]
pub mod limits;
#[path = "palette.rs"]
pub mod palette;
#[path = "pathutil.rs"]
pub mod pathutil;
#[path = "preview.rs"]
pub mod preview;
#[path = "search.rs"]
pub mod search;
#[path = "symbols.rs"]
pub mod symbols;
#[path = "tree.rs"]
pub mod tree;
#[path = "ui.rs"]
pub mod ui;
#[path = "walk.rs"]
pub mod walk;
