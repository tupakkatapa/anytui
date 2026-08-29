use ratatui::{
    style::{Color, Modifier, Style},
    widgets::{BorderType, block::Title},
};

// TUI Suite brand colors - clean, modern palette
pub struct Theme {
    pub bg: Color,
    pub fg: Color,
    pub accent: Color,
    pub accent_dim: Color,
    pub selected_bg: Color,
    pub selected_fg: Color,
    pub error: Color,
    pub success: Color,
    pub warning: Color,
    pub muted: Color,
    /// No colour available: emphasis has to come from text attributes.
    pub plain: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self::for_terminal(
            std::env::var("TERM").ok().as_deref(),
            std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
        )
    }
}

impl Theme {
    /// Pick a palette for a terminal.
    ///
    /// The RGB palette is the default and only steps down for terminals known
    /// not to render it. Requiring a positive signal such as `COLORTERM`
    /// instead would downgrade capable terminals, since that variable is
    /// routinely dropped by tmux and over ssh.
    #[must_use]
    pub fn for_terminal(term: Option<&str>, no_color: bool) -> Self {
        let term = term.unwrap_or("");
        if no_color || term == "dumb" {
            return Self::monochrome();
        }
        // The Linux console and the vt-series render 16 colours at most.
        if term.is_empty() || term == "linux" || term.starts_with("vt") {
            return Self::ansi16();
        }
        Self::truecolor()
    }
}

impl Theme {
    pub const BORDER_TYPE: BorderType = BorderType::Rounded;

    /// The 24-bit palette, used when the terminal advertises truecolor.
    #[must_use]
    pub fn truecolor() -> Self {
        Self {
            bg: Color::Reset,
            fg: Color::Rgb(220, 220, 220),          // Soft white
            accent: Color::Rgb(138, 180, 248),      // Soft blue
            accent_dim: Color::Rgb(88, 88, 88),     // Dim gray
            selected_bg: Color::Rgb(138, 180, 248), // Soft blue bg
            selected_fg: Color::Rgb(30, 30, 30),    // Dark text on selection
            error: Color::Rgb(242, 139, 130),       // Soft red
            success: Color::Rgb(129, 201, 149),     // Soft green
            warning: Color::Rgb(253, 214, 99),      // Soft yellow
            muted: Color::Rgb(120, 120, 120),       // Medium gray
            plain: false,
        }
    }

    /// The 16-colour fallback. Uses the terminal's own palette, so it stays
    /// readable on a light background and in a bare TTY -- which is exactly
    /// where `nettui` gets used when there is no desktop yet.
    #[must_use]
    pub fn ansi16() -> Self {
        Self {
            bg: Color::Reset,
            fg: Color::Reset,
            accent: Color::Blue,
            accent_dim: Color::DarkGray,
            selected_bg: Color::Blue,
            selected_fg: Color::Black,
            error: Color::Red,
            success: Color::Green,
            warning: Color::Yellow,
            muted: Color::DarkGray,
            plain: false,
        }
    }

    /// No colour at all: selection and emphasis fall back to text attributes.
    #[must_use]
    pub fn monochrome() -> Self {
        Self {
            bg: Color::Reset,
            fg: Color::Reset,
            accent: Color::Reset,
            accent_dim: Color::Reset,
            selected_bg: Color::Reset,
            selected_fg: Color::Reset,
            error: Color::Reset,
            success: Color::Reset,
            warning: Color::Reset,
            muted: Color::Reset,
            plain: true,
        }
    }

    #[must_use]
    pub fn normal(&self) -> Style {
        Style::default().fg(self.fg)
    }

    #[must_use]
    pub fn highlight(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    /// Selection needs to stay visible without colour, so fall back to
    /// reversing the cell.
    #[must_use]
    pub fn selected(&self) -> Style {
        if self.plain {
            return Style::default().add_modifier(Modifier::REVERSED);
        }
        Style::default()
            .fg(self.selected_fg)
            .bg(self.selected_bg)
            .add_modifier(Modifier::BOLD)
    }

    #[must_use]
    pub fn muted(&self) -> Style {
        if self.plain {
            return Style::default().add_modifier(Modifier::DIM);
        }
        Style::default().fg(self.muted)
    }

    /// Without colour an error would read as ordinary text, so emphasise it.
    #[must_use]
    pub fn error(&self) -> Style {
        if self.plain {
            return Style::default().add_modifier(Modifier::BOLD);
        }
        Style::default().fg(self.error)
    }

    #[must_use]
    pub fn success(&self) -> Style {
        Style::default().fg(self.success)
    }

    #[must_use]
    pub fn warning(&self) -> Style {
        if self.plain {
            return Style::default().add_modifier(Modifier::BOLD);
        }
        Style::default().fg(self.warning)
    }

    #[must_use]
    pub fn title(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    #[must_use]
    pub fn border(&self) -> Style {
        Style::default().fg(self.accent_dim)
    }

    #[must_use]
    pub fn border_focused(&self) -> Style {
        Style::default().fg(self.accent)
    }

    #[must_use]
    pub fn brand_title<'a>(&self, name: &'a str) -> Title<'a> {
        Title::from(format!(" {name} "))
    }
}
