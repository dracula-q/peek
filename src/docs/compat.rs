//! Host types used by the docs viewer. Library builds re-export peek internals.

pub use crate::commands::CommandSpec;
pub use crate::data::cmd::run_capture_timeout;
pub use crate::format::Format;
pub use crate::highlight::highlight_code;
pub use crate::theme::{Theme, ThemeName};
pub use crate::viewers::ViewerAction;
