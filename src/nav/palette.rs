//! Colour palette for nav widgets. Converted from the host theme by `mod.rs`.

use ratatui::style::Color;

#[derive(Debug, Clone, Copy)]
pub struct NavPalette {
    pub bg: Color,
    pub fg: Color,
    pub muted: Color,
    pub border: Color,
    pub accent: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    pub search_bg: Color,
    pub search_fg: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub info: Color,
}

impl Default for NavPalette {
    fn default() -> Self {
        Self {
            bg: Color::Reset,
            fg: Color::Reset,
            muted: Color::DarkGray,
            border: Color::DarkGray,
            accent: Color::Cyan,
            selection_bg: Color::Blue,
            selection_fg: Color::Black,
            search_bg: Color::Yellow,
            search_fg: Color::Black,
            success: Color::Green,
            warning: Color::Yellow,
            error: Color::Red,
            info: Color::Blue,
        }
    }
}
