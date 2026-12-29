use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeName {
    Kitty,
    CatppuccinMocha,
    TokyoNight,
    Light,
}

impl ThemeName {
    pub fn next(self) -> Self {
        match self {
            ThemeName::Kitty => ThemeName::CatppuccinMocha,
            ThemeName::CatppuccinMocha => ThemeName::TokyoNight,
            ThemeName::TokyoNight => ThemeName::Light,
            ThemeName::Light => ThemeName::Kitty,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeName::Kitty => "kitty",
            ThemeName::CatppuccinMocha => "catppuccin-mocha",
            ThemeName::TokyoNight => "tokyo-night",
            ThemeName::Light => "light",
        }
    }

    pub fn is_light(self) -> bool {
        matches!(self, ThemeName::Light)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "kitty" => Some(ThemeName::Kitty),
            "catppuccin-mocha" | "catppuccin" => Some(ThemeName::CatppuccinMocha),
            "tokyo-night" | "tokyo" => Some(ThemeName::TokyoNight),
            "light" => Some(ThemeName::Light),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub name: ThemeName,
    pub bg: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub fg: Color,
    pub muted: Color,
    pub border: Color,
    pub accent: Color,
    pub accent_secondary: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    pub search_bg: Color,
    pub search_fg: Color,
    pub search_active_bg: Color,
    pub search_active_fg: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub info: Color,
    pub tip: Color,
    pub important: Color,
    // Markdown headings H1..H6
    pub h1: Color,
    pub h2: Color,
    pub h3: Color,
    pub h4: Color,
    pub h5: Color,
    pub h6: Color,
    pub inline_code_fg: Color,
    pub inline_code_bg: Color,
    pub code_block_bg: Color,
    pub quote_bar: Color,
    pub link: Color,
    // Data types (JSON / YAML / TOML / CSV)
    pub key: Color,
    pub string: Color,
    pub number: Color,
    pub boolean: Color,
    pub null: Color,
    pub tree_guide: Color,
}

impl Theme {
    pub fn from_name(name: ThemeName) -> Self {
        match name {
            ThemeName::Kitty => Self::kitty(),
            ThemeName::CatppuccinMocha => Self::catppuccin_mocha(),
            ThemeName::TokyoNight => Self::tokyo_night(),
            ThemeName::Light => Self::light(),
        }
    }

    /// Uses Kitty's native terminal ANSI colors & transparent background seamlessly.
    pub fn kitty() -> Self {
        Self {
            name: ThemeName::Kitty,
            bg: Color::Reset,
            surface: Color::Reset,
            surface_alt: Color::Black,
            fg: Color::Reset,
            muted: Color::DarkGray,
            border: Color::DarkGray,
            accent: Color::Cyan,
            accent_secondary: Color::Magenta,
            selection_bg: Color::Blue,
            selection_fg: Color::Black,
            search_bg: Color::Yellow,
            search_fg: Color::Black,
            search_active_bg: Color::LightMagenta,
            search_active_fg: Color::Black,
            success: Color::Green,
            warning: Color::Yellow,
            error: Color::Red,
            info: Color::Blue,
            tip: Color::Green,
            important: Color::Magenta,
            h1: Color::LightCyan,
            h2: Color::LightBlue,
            h3: Color::LightMagenta,
            h4: Color::LightGreen,
            h5: Color::Yellow,
            h6: Color::Gray,
            inline_code_fg: Color::LightYellow,
            inline_code_bg: Color::Black,
            code_block_bg: Color::Reset,
            quote_bar: Color::Cyan,
            link: Color::LightBlue,
            key: Color::LightCyan,
            string: Color::Green,
            number: Color::Yellow,
            boolean: Color::Magenta,
            null: Color::DarkGray,
            tree_guide: Color::DarkGray,
        }
    }

    pub fn catppuccin_mocha() -> Self {
        Self {
            name: ThemeName::CatppuccinMocha,
            bg: Color::Rgb(30, 30, 46),                  // Base
            surface: Color::Rgb(49, 50, 68),             // Surface0
            surface_alt: Color::Rgb(36, 39, 58),         // Mantle-ish
            fg: Color::Rgb(205, 214, 244),               // Text
            muted: Color::Rgb(147, 153, 178),            // Overlay2
            border: Color::Rgb(88, 91, 112),             // Surface2
            accent: Color::Rgb(137, 180, 250),           // Blue
            accent_secondary: Color::Rgb(203, 166, 247), // Mauve
            selection_bg: Color::Rgb(69, 71, 90),        // Surface1
            selection_fg: Color::Rgb(205, 214, 244),
            search_bg: Color::Rgb(249, 226, 175), // Yellow
            search_fg: Color::Rgb(30, 30, 46),
            search_active_bg: Color::Rgb(250, 179, 135), // Peach
            search_active_fg: Color::Rgb(30, 30, 46),
            success: Color::Rgb(166, 227, 161),        // Green
            warning: Color::Rgb(249, 226, 175),        // Yellow
            error: Color::Rgb(243, 139, 168),          // Red
            info: Color::Rgb(137, 180, 250),           // Blue
            tip: Color::Rgb(166, 227, 161),            // Green
            important: Color::Rgb(203, 166, 247),      // Mauve
            h1: Color::Rgb(137, 220, 235),             // Sky
            h2: Color::Rgb(137, 180, 250),             // Blue
            h3: Color::Rgb(203, 166, 247),             // Mauve
            h4: Color::Rgb(166, 227, 161),             // Green
            h5: Color::Rgb(249, 226, 175),             // Yellow
            h6: Color::Rgb(186, 194, 222),             // Subtext1
            inline_code_fg: Color::Rgb(250, 179, 135), // Peach
            inline_code_bg: Color::Rgb(49, 50, 68),
            code_block_bg: Color::Rgb(24, 24, 37), // Mantle
            quote_bar: Color::Rgb(148, 226, 213),  // Teal
            link: Color::Rgb(137, 180, 250),
            key: Color::Rgb(137, 220, 235),     // Sky
            string: Color::Rgb(166, 227, 161),  // Green
            number: Color::Rgb(250, 179, 135),  // Peach
            boolean: Color::Rgb(203, 166, 247), // Mauve
            null: Color::Rgb(127, 132, 156),    // Overlay1
            tree_guide: Color::Rgb(88, 91, 112),
        }
    }

    pub fn tokyo_night() -> Self {
        Self {
            name: ThemeName::TokyoNight,
            bg: Color::Rgb(26, 27, 38),
            surface: Color::Rgb(36, 40, 59),
            surface_alt: Color::Rgb(31, 35, 53),
            fg: Color::Rgb(192, 202, 245),
            muted: Color::Rgb(122, 133, 173),
            border: Color::Rgb(65, 72, 104),
            accent: Color::Rgb(122, 162, 247),
            accent_secondary: Color::Rgb(187, 154, 247),
            selection_bg: Color::Rgb(47, 53, 79),
            selection_fg: Color::Rgb(220, 228, 255),
            search_bg: Color::Rgb(224, 175, 104),
            search_fg: Color::Rgb(26, 27, 38),
            search_active_bg: Color::Rgb(255, 158, 100),
            search_active_fg: Color::Rgb(26, 27, 38),
            success: Color::Rgb(158, 206, 106),
            warning: Color::Rgb(224, 175, 104),
            error: Color::Rgb(247, 118, 142),
            info: Color::Rgb(125, 207, 255),
            tip: Color::Rgb(158, 206, 106),
            important: Color::Rgb(187, 154, 247),
            h1: Color::Rgb(125, 207, 255),
            h2: Color::Rgb(122, 162, 247),
            h3: Color::Rgb(187, 154, 247),
            h4: Color::Rgb(158, 206, 106),
            h5: Color::Rgb(224, 175, 104),
            h6: Color::Rgb(169, 177, 214),
            inline_code_fg: Color::Rgb(255, 158, 100),
            inline_code_bg: Color::Rgb(36, 40, 59),
            code_block_bg: Color::Rgb(22, 22, 30),
            quote_bar: Color::Rgb(115, 218, 202),
            link: Color::Rgb(125, 207, 255),
            key: Color::Rgb(125, 207, 255),
            string: Color::Rgb(158, 206, 106),
            number: Color::Rgb(255, 158, 100),
            boolean: Color::Rgb(187, 154, 247),
            null: Color::Rgb(86, 95, 137),
            tree_guide: Color::Rgb(65, 72, 104),
        }
    }

    pub fn light() -> Self {
        Self {
            name: ThemeName::Light,
            bg: Color::Rgb(250, 250, 252),
            surface: Color::Rgb(235, 238, 245),
            surface_alt: Color::Rgb(242, 244, 248),
            fg: Color::Rgb(36, 41, 47),
            muted: Color::Rgb(101, 109, 118),
            border: Color::Rgb(196, 203, 213),
            accent: Color::Rgb(9, 105, 218),
            accent_secondary: Color::Rgb(130, 80, 223),
            selection_bg: Color::Rgb(210, 228, 252),
            selection_fg: Color::Rgb(20, 24, 31),
            search_bg: Color::Rgb(255, 224, 130),
            search_fg: Color::Rgb(36, 41, 47),
            search_active_bg: Color::Rgb(255, 171, 64),
            search_active_fg: Color::Rgb(36, 41, 47),
            success: Color::Rgb(26, 127, 55),
            warning: Color::Rgb(154, 103, 0),
            error: Color::Rgb(207, 34, 46),
            info: Color::Rgb(9, 105, 218),
            tip: Color::Rgb(26, 127, 55),
            important: Color::Rgb(130, 80, 223),
            h1: Color::Rgb(9, 105, 218),
            h2: Color::Rgb(5, 80, 174),
            h3: Color::Rgb(130, 80, 223),
            h4: Color::Rgb(26, 127, 55),
            h5: Color::Rgb(154, 103, 0),
            h6: Color::Rgb(87, 96, 106),
            inline_code_fg: Color::Rgb(175, 45, 70),
            inline_code_bg: Color::Rgb(235, 238, 245),
            code_block_bg: Color::Rgb(242, 244, 248),
            quote_bar: Color::Rgb(9, 105, 218),
            link: Color::Rgb(9, 105, 218),
            key: Color::Rgb(9, 105, 218),
            string: Color::Rgb(26, 127, 55),
            number: Color::Rgb(188, 76, 0),
            boolean: Color::Rgb(130, 80, 223),
            null: Color::Rgb(120, 128, 138),
            tree_guide: Color::Rgb(180, 188, 200),
        }
    }

    pub fn base_style(&self) -> Style {
        Style::default().fg(self.fg).bg(self.bg)
    }

    pub fn surface_style(&self) -> Style {
        Style::default().fg(self.fg).bg(self.surface)
    }

    pub fn muted_style(&self) -> Style {
        Style::default().fg(self.muted).bg(self.bg)
    }

    pub fn border_style(&self) -> Style {
        Style::default().fg(self.border).bg(self.bg)
    }

    pub fn active_border_style(&self) -> Style {
        Style::default().fg(self.accent).bg(self.bg)
    }

    pub fn selection_style(&self) -> Style {
        Style::default()
            .fg(self.selection_fg)
            .bg(self.selection_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn heading_color(&self, level: u8) -> Color {
        match level {
            1 => self.h1,
            2 => self.h2,
            3 => self.h3,
            4 => self.h4,
            5 => self.h5,
            _ => self.h6,
        }
    }
}
